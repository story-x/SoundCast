use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, DISPLAY_DEVICEW,
    HDC, HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};

const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 0x00000001;
const DISPLAY_DEVICE_ACTIVE: u32 = 0x00000001;
const MONITORINFOF_PRIMARY: u32 = 0x00000001;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    /// 稳定硬件标识（优先 PnP 显示器设备接口路径，回退为系统设备名）
    pub id: String,
    /// 系统设备名，例如 \\.\DISPLAY1
    pub device_name: String,
    /// 短名称，例如 DISPLAY1
    pub short_name: String,
    /// 型号与分辨率描述，例如 HKC2721 · 2560x1440
    pub detail: String,
    /// 友好显示名称，例如 "DISPLAY1 - HKC2721 (主屏, 2560x1440)"
    pub display_label: String,
    pub is_primary: bool,
}

#[derive(Debug, Clone)]
pub struct WindowMonitor {
    pub id: String,
    pub device_name: String,
    pub short_name: String,
}

fn wide_slice_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

fn non_empty_trimmed(s: String) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 查询连接在指定显示适配器上的物理显示器稳定 PnP ID 与友好名称
fn query_monitor_device(adapter_name: &[u16; 32]) -> (Option<String>, Option<String>) {
    let mut fallback: (Option<String>, Option<String>) = (None, None);
    unsafe {
        for dev_num in 0..8 {
            let mut dd = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            if !EnumDisplayDevicesW(
                PCWSTR(adapter_name.as_ptr()),
                dev_num,
                &mut dd,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
            .as_bool()
            {
                break;
            }
            let dev_id = non_empty_trimmed(wide_slice_to_string(&dd.DeviceID));
            let friendly = non_empty_trimmed(wide_slice_to_string(&dd.DeviceString));
            if (dd.StateFlags & DISPLAY_DEVICE_ACTIVE) != 0 && dev_id.is_some() {
                return (dev_id, friendly);
            }
            if fallback.0.is_none() && (dev_id.is_some() || fallback.1.is_none()) {
                fallback = (dev_id, friendly);
            }
        }

        if fallback.0.is_some() {
            return fallback;
        }

        let mut dd = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        if EnumDisplayDevicesW(PCWSTR(adapter_name.as_ptr()), 0, &mut dd, 0).as_bool() {
            let dev_id = non_empty_trimmed(wide_slice_to_string(&dd.DeviceID));
            let friendly =
                non_empty_trimmed(wide_slice_to_string(&dd.DeviceString)).or(fallback.1);
            return (dev_id, friendly);
        }
    }
    fallback
}

/// 从显示器 PnP 设备 ID 中提取厂商/型号代码（如 HKC2721、MTI2775）
pub fn extract_monitor_code(stable_id: &str) -> Option<String> {
    if stable_id.contains('#') {
        let mut parts = stable_id.split('#');
        let prefix = parts.next()?;
        let code = parts.next()?.trim();
        if prefix.to_ascii_uppercase().ends_with("DISPLAY") && !code.is_empty() {
            return Some(code.to_string());
        }
    } else if stable_id.contains('\\') {
        let mut parts = stable_id.split('\\');
        let prefix = parts.next()?;
        let code = parts.next()?.trim();
        if prefix.eq_ignore_ascii_case("MONITOR") && !code.is_empty() {
            return Some(code.to_string());
        }
    }
    None
}

/// 枚举当前所有连接且活跃的显示器
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let ptr = &mut monitors as *mut Vec<MonitorInfo>;
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_monitor_proc),
            LPARAM(ptr as isize),
        );
    }
    // 主屏排在最前面，其余按设备名排序
    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then_with(|| a.device_name.cmp(&b.device_name))
    });
    monitors
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let monitors = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;

    if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _).as_bool() {
        let device_name = wide_slice_to_string(&info.szDevice);
        let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
        let rc = info.monitorInfo.rcMonitor;
        let width = rc.right - rc.left;
        let height = rc.bottom - rc.top;

        let short_id = device_name
            .strip_prefix("\\\\.\\")
            .unwrap_or(&device_name)
            .to_string();
        let (stable_id_opt, friendly_opt) = query_monitor_device(&info.szDevice);
        let id = stable_id_opt.unwrap_or_else(|| device_name.clone());
        let model = friendly_opt
            .filter(|m| m != "Generic PnP Monitor" && m != "通用即插即用监视器")
            .or_else(|| extract_monitor_code(&id));

        let mut tags = Vec::new();
        if is_primary {
            tags.push("主屏".to_string());
        }
        tags.push(format!("{width}x{height}"));

        let detail = match &model {
            Some(m) => format!("{m} · {width}x{height}"),
            None => format!("标准显示器 · {width}x{height}"),
        };

        let display_label = match model {
            Some(m) => format!("{short_id} - {m} ({})", tags.join(", ")),
            None => format!("{short_id} ({})", tags.join(", ")),
        };

        monitors.push(MonitorInfo {
            id,
            device_name,
            short_name: short_id,
            detail,
            display_label,
            is_primary,
        });
    }
    BOOL(1)
}

/// 获取指定窗口当前所在显示器的稳定 ID 与设备名
pub fn monitor_for_window(hwnd: HWND) -> Option<WindowMonitor> {
    unsafe {
        let hmonitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmonitor.0.is_null() {
            return None;
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut _).as_bool() {
            let device_name = wide_slice_to_string(&info.szDevice);
            if !device_name.is_empty() {
                let (stable_id, _) = query_monitor_device(&info.szDevice);
                let id = stable_id.unwrap_or_else(|| device_name.clone());
                let short_name = device_name
                    .strip_prefix("\\\\.\\")
                    .unwrap_or(&device_name)
                    .to_string();
                return Some(WindowMonitor {
                    id,
                    device_name,
                    short_name,
                });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::extract_monitor_code;

    #[test]
    fn extract_code_from_device_interface_path() {
        let path = r"\\?\DISPLAY#HKC2721#5&35dd30ad&8&UID28928#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
        assert_eq!(extract_monitor_code(path).as_deref(), Some("HKC2721"));
    }

    #[test]
    fn extract_code_from_monitor_device_id() {
        let id = r"MONITOR\MTI2775\{4d36e96e-e325-11ce-bfc1-08002be10318}\0004";
        assert_eq!(extract_monitor_code(id).as_deref(), Some("MTI2775"));
    }

    #[test]
    fn extract_code_ignores_gdi_display_name() {
        assert_eq!(extract_monitor_code(r"\\.\DISPLAY1"), None);
    }
}

