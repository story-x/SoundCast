use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};

const RUN_REG_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_RUN_NAME: &str = "SoundCast";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseAction {
    #[default]
    Ask,
    HideToTray,
    ExitApp,
}

impl CloseAction {
    pub fn to_index(self) -> i32 {
        match self {
            CloseAction::Ask => 0,
            CloseAction::HideToTray => 1,
            CloseAction::ExitApp => 2,
        }
    }

    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => CloseAction::HideToTray,
            2 => CloseAction::ExitApp,
            _ => CloseAction::Ask,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn to_index(self) -> i32 {
        match self {
            ThemeMode::System => 0,
            ThemeMode::Light => 1,
            ThemeMode::Dark => 2,
        }
    }

    pub fn from_index(idx: i32) -> Self {
        match idx {
            1 => ThemeMode::Light,
            2 => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// 是否开启自动切换
    pub enabled: bool,
    /// 窗口移动防抖延迟（毫秒）
    pub debounce_ms: u64,
    /// 点击关闭按钮时的行为（每次询问 / 隐藏到托盘 / 退出应用）
    pub close_action: CloseAction,
    /// 设置界面主题模式（跟随系统 / 浅色 / 深色）
    pub theme_mode: ThemeMode,
    /// 显示器稳定标识（PnP DeviceID，兼容旧版 \\.\DISPLAY1 键名） -> 音频播放设备 ID
    pub monitor_audio_map: BTreeMap<String, String>,
    /// 显示器稳定标识（PnP DeviceID，兼容旧版 \\.\DISPLAY1 键名） -> 目标主音量百分比 (0..=100)
    pub monitor_volume_map: BTreeMap<String, u8>,
    /// 忽略的进程名（小写，不含路径）
    pub ignored_processes: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            debounce_ms: 150,
            close_action: CloseAction::Ask,
            theme_mode: ThemeMode::System,
            monitor_audio_map: BTreeMap::new(),
            monitor_volume_map: BTreeMap::new(),
            ignored_processes: Vec::new(),
        }
    }
}

impl AppConfig {
    /// 获取配置文件路径：如果 exe 同目录已存在 config.toml，则使用便携模式；否则存放在 %APPDATA%\SoundCast\config.toml
    pub fn config_path() -> PathBuf {
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(dir) = exe_path.parent() {
                let portable = dir.join("config.toml");
                if portable.exists() {
                    return portable;
                }
            }
        }

        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        appdata.join("SoundCast").join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(cfg) = toml::from_str::<AppConfig>(&content) {
                return cfg;
            }
        }
        let default_cfg = Self::default();
        let _ = default_cfg.save();
        default_cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let content = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&path, content).map_err(|e| e.to_string())
    }

    pub fn is_process_ignored(&self, exe_name_lower: &str) -> bool {
        self.ignored_processes
            .iter()
            .any(|p| p.eq_ignore_ascii_case(exe_name_lower))
    }

    pub fn audio_device_for_monitor(
        &self,
        mon_id: &str,
        legacy_device_name: &str,
    ) -> Option<&String> {
        self.monitor_audio_map.get(mon_id).or_else(|| {
            (mon_id != legacy_device_name)
                .then(|| self.monitor_audio_map.get(legacy_device_name))
                .flatten()
        })
    }

    pub fn volume_for_monitor(&self, mon_id: &str, legacy_device_name: &str) -> Option<u8> {
        self.monitor_volume_map.get(mon_id).copied().or_else(|| {
            (mon_id != legacy_device_name)
                .then(|| self.monitor_volume_map.get(legacy_device_name).copied())
                .flatten()
        })
    }

    /// 将旧版以 \\.\DISPLAYx 为键的映射自动迁移为稳定显示器 PnP ID
    pub fn migrate_monitor_keys(&mut self, monitors: &[crate::monitor::MonitorInfo]) -> bool {
        fn migrate_map<V>(
            map: &mut BTreeMap<String, V>,
            monitors: &[crate::monitor::MonitorInfo],
        ) -> bool {
            let mut changed = false;
            for mon in monitors {
                if mon.id != mon.device_name {
                    if let Some(val) = map.remove(&mon.device_name) {
                        map.entry(mon.id.clone()).or_insert(val);
                        changed = true;
                    }
                }
            }
            changed
        }

        let audio_changed = migrate_map(&mut self.monitor_audio_map, monitors);
        let vol_changed = migrate_map(&mut self.monitor_volume_map, monitors);
        audio_changed || vol_changed
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 查询是否已开启开机自启动
pub fn is_auto_start_enabled() -> bool {
    unsafe {
        let subkey = to_wide_null(RUN_REG_PATH);
        let value_name = to_wide_null(APP_RUN_NAME);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }

        let mut size: u32 = 0;
        let exists = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        exists
    }
}

/// 设置或取消开机自启动
pub fn set_auto_start(enable: bool) -> Result<(), String> {
    unsafe {
        let subkey = to_wide_null(RUN_REG_PATH);
        let value_name = to_wide_null(APP_RUN_NAME);
        let mut hkey = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("无法打开注册表项: {e}"))?;

        let result = if enable {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let quoted = format!("\"{}\"", exe.display());
            let data = to_wide_null(&quoted);
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            RegSetValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                0,
                REG_SZ,
                Some(bytes),
            )
            .ok()
            .map_err(|e| format!("写入开机自启失败: {e}"))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            Ok(())
        };

        let _ = RegCloseKey(hkey);
        result
    }
}

pub fn open_config_in_editor() {
    let path = AppConfig::config_path();
    if !path.exists() {
        let _ = AppConfig::default().save();
    }
    let _ = std::process::Command::new("notepad.exe")
        .arg(&path)
        .spawn();
}

#[allow(dead_code)]
fn _unused_pwstr(_: PWSTR) {}

#[cfg(test)]
mod tests {
    use super::AppConfig;
    use crate::monitor::MonitorInfo;

    fn sample_monitor(id: &str, device_name: &str, is_primary: bool) -> MonitorInfo {
        MonitorInfo {
            id: id.to_string(),
            device_name: device_name.to_string(),
            short_name: device_name
                .strip_prefix("\\\\.\\")
                .unwrap_or(device_name)
                .to_string(),
            detail: "HKC2721 · 2560x1440".to_string(),
            display_label: "DISPLAY1".to_string(),
            is_primary,
        }
    }

    #[test]
    fn lookup_prefers_stable_id_and_falls_back_to_legacy_name() {
        let mut cfg = AppConfig::default();
        let stable_id = r"\\?\DISPLAY#HKC2721#uid1#{guid}";
        let legacy = r"\\.\DISPLAY1";

        cfg.monitor_audio_map
            .insert(legacy.to_string(), "legacy-dev".to_string());
        cfg.monitor_volume_map.insert(legacy.to_string(), 40);
        assert_eq!(
            cfg.audio_device_for_monitor(stable_id, legacy)
                .map(String::as_str),
            Some("legacy-dev")
        );
        assert_eq!(cfg.volume_for_monitor(stable_id, legacy), Some(40));

        cfg.monitor_audio_map
            .insert(stable_id.to_string(), "stable-dev".to_string());
        cfg.monitor_volume_map.insert(stable_id.to_string(), 85);
        assert_eq!(
            cfg.audio_device_for_monitor(stable_id, legacy)
                .map(String::as_str),
            Some("stable-dev")
        );
        assert_eq!(cfg.volume_for_monitor(stable_id, legacy), Some(85));
    }

    #[test]
    fn migrate_monitor_keys_moves_legacy_entries_without_overwriting_stable() {
        let id1 = r"\\?\DISPLAY#HKC2721#uid1#{guid}";
        let id2 = r"\\?\DISPLAY#MTI2775#uid2#{guid}";
        let monitors = vec![
            sample_monitor(id1, r"\\.\DISPLAY1", true),
            sample_monitor(id2, r"\\.\DISPLAY2", false),
        ];

        let mut cfg = AppConfig::default();
        cfg.monitor_audio_map
            .insert(r"\\.\DISPLAY1".to_string(), "dev-a".to_string());
        cfg.monitor_audio_map
            .insert(r"\\.\DISPLAY2".to_string(), "old-dev-b".to_string());
        cfg.monitor_audio_map
            .insert(id2.to_string(), "keep-dev-b".to_string());
        cfg.monitor_audio_map
            .insert("OTHER_UNCONNECTED".to_string(), "dev-c".to_string());

        cfg.monitor_volume_map
            .insert(r"\\.\DISPLAY1".to_string(), 75);
        cfg.monitor_volume_map
            .insert(r"\\.\DISPLAY2".to_string(), 10);
        cfg.monitor_volume_map.insert(id2.to_string(), 100);

        assert!(cfg.migrate_monitor_keys(&monitors));
        assert!(!cfg.monitor_audio_map.contains_key(r"\\.\DISPLAY1"));
        assert!(!cfg.monitor_audio_map.contains_key(r"\\.\DISPLAY2"));
        assert_eq!(
            cfg.monitor_audio_map.get(id1).map(String::as_str),
            Some("dev-a")
        );
        assert_eq!(
            cfg.monitor_audio_map.get(id2).map(String::as_str),
            Some("keep-dev-b")
        );
        assert_eq!(
            cfg.monitor_audio_map
                .get("OTHER_UNCONNECTED")
                .map(String::as_str),
            Some("dev-c")
        );
        assert_eq!(cfg.monitor_volume_map.get(id1).copied(), Some(75));
        assert_eq!(cfg.monitor_volume_map.get(id2).copied(), Some(100));
        assert!(!cfg.migrate_monitor_keys(&monitors));
    }
}

