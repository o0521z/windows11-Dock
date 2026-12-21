//! Lightweight native Windows 11 telemetry, local clock, edge-reveal cursor check,
//! media/volume key dispatch, and Registry autostart management.

use dock_core::{LocalClock, SystemMetrics};

/// Stateful CPU & RAM sampler backed by `GetSystemTimes` and `GlobalMemoryStatusEx`.
#[derive(Debug, Default)]
pub struct SystemSampler {
    prev_idle: u64,
    prev_total: u64,
    initialized: bool,
}

impl SystemSampler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sample(&mut self) -> SystemMetrics {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::FILETIME;
            use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
            use windows::Win32::System::Threading::GetSystemTimes;

            let ft_to_u64 = |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);

            let mut idle = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            let cpu_percent = if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let idle_v = ft_to_u64(idle);
                let total_v = ft_to_u64(kernel).saturating_add(ft_to_u64(user));
                let pct = if self.initialized {
                    let d_idle = idle_v.saturating_sub(self.prev_idle);
                    let d_total = total_v.saturating_sub(self.prev_total);
                    if d_total > 0 {
                        ((d_total.saturating_sub(d_idle)) as f64 / d_total as f64 * 100.0) as f32
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                self.prev_idle = idle_v;
                self.prev_total = total_v;
                self.initialized = true;
                pct.clamp(0.0, 100.0)
            } else {
                0.0
            };

            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            let (ram_percent, ram_used_gb, ram_total_gb) = if GlobalMemoryStatusEx(&mut mem).is_ok() {
                let total_gb = mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0);
                let avail_gb = mem.ullAvailPhys as f64 / (1024.0 * 1024.0 * 1024.0);
                let used_gb = (total_gb - avail_gb).max(0.0);
                (mem.dwMemoryLoad as f32, used_gb as f32, total_gb as f32)
            } else {
                (0.0, 0.0, 0.0)
            };

            SystemMetrics {
                cpu_percent,
                ram_percent,
                ram_used_gb,
                ram_total_gb,
            }
        }

        #[cfg(not(windows))]
        {
            let _ = (&mut self.prev_idle, &mut self.prev_total, &mut self.initialized);
            SystemMetrics::default()
        }
    }
}

/// Reads the exact local wall-clock date & time from Windows `GetLocalTime`.
pub fn local_clock_now() -> Option<LocalClock> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        let st = GetLocalTime();
        Some(LocalClock {
            year: st.wYear,
            month: st.wMonth as u8,
            day: st.wDay as u8,
            hour: st.wHour as u8,
            minute: st.wMinute as u8,
            weekday: (st.wDayOfWeek % 7) as u8,
        })
    }

    #[cfg(not(windows))]
    {
        None
    }
}

/// Reads the foreground window's active keyboard layout & IME conversion mode
/// (e.g. `"中"` for Chinese IME native mode, `"英"` for English, `"日"`, `"韩"`).
pub fn current_input_method_label(dock_raw_hwnd: usize) -> Option<String> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
        use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, SendMessageTimeoutW, SMTO_ABORTIFHUNG,
        };

        const WM_IME_CONTROL: u32 = 0x0283;
        const IMC_GETCONVERSIONMODE: usize = 0x0001;
        const IMC_GETOPENSTATUS: usize = 0x0005;
        const IME_CMODE_NATIVE: usize = 0x0001;

        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg.0 as usize == dock_raw_hwnd {
            return None;
        }
        let tid = GetWindowThreadProcessId(fg, None);
        if tid == 0 {
            return None;
        }
        let hkl = GetKeyboardLayout(tid);
        let primary_lang = (hkl.0 as usize) & 0x03FF;
        match primary_lang {
            0x04 => {
                // Chinese layout: check whether the IME is currently in Chinese or English mode.
                let ime_hwnd = ImmGetDefaultIMEWnd(fg);
                if !ime_hwnd.0.is_null() {
                    let mut open_status: usize = 0;
                    let open_ok = SendMessageTimeoutW(
                        ime_hwnd,
                        WM_IME_CONTROL,
                        WPARAM(IMC_GETOPENSTATUS),
                        LPARAM(0),
                        SMTO_ABORTIFHUNG,
                        40,
                        Some(&mut open_status),
                    )
                    .0 != 0;
                    let mut conv_mode: usize = 0;
                    let conv_ok = SendMessageTimeoutW(
                        ime_hwnd,
                        WM_IME_CONTROL,
                        WPARAM(IMC_GETCONVERSIONMODE),
                        LPARAM(0),
                        SMTO_ABORTIFHUNG,
                        40,
                        Some(&mut conv_mode),
                    )
                    .0 != 0;
                    if open_ok && open_status == 0 {
                        return Some("英".to_string());
                    }
                    if conv_ok {
                        return Some(if (conv_mode & IME_CMODE_NATIVE) != 0 {
                            "中".to_string()
                        } else {
                            "英".to_string()
                        });
                    }
                }
                Some("中".to_string())
            }
            0x09 => Some("英".to_string()),
            0x11 => Some("日".to_string()),
            0x12 => Some("韩".to_string()),
            _ => Some("英".to_string()),
        }
    }

    #[cfg(not(windows))]
    {
        let _ = dock_raw_hwnd;
        None
    }
}

#[cfg(any(windows, test))]
fn at_edge(m: crate::MonitorRect, x: i32, y: i32, edge_px: i32) -> bool {
    let bottom = m.top.saturating_add(m.height);
    (m.left..m.left.saturating_add(m.width)).contains(&x)
        && (bottom.saturating_sub(edge_px.max(2)).max(m.top)..bottom).contains(&y)
}

#[test]
fn edge_excludes_adjacent_monitors() {
    let m = crate::MonitorRect { left: -1920, top: -1080, width: 1920, height: 1080 };
    assert!(at_edge(m, -1, -4, 4));
    assert!(!at_edge(m, 0, -1, 4));
    assert!(!at_edge(m, -1, 0, 4));
    assert!(!at_edge(m, -1, -5, 4));
}

/// Returns the current global cursor position in physical screen coordinates.
pub fn cursor_pos() -> Option<(i32, i32)> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            return Some((pt.x, pt.y));
        }
        None
    }

    #[cfg(not(windows))]
    {
        None
    }
}

/// Checks whether the desktop cursor is touching the bottom `edge_px` trigger strip
/// of the current monitor (used to glide up an auto-hidden dock).
pub fn is_cursor_at_bottom_edge(monitor: crate::MonitorRect, edge_px: i32) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            return at_edge(monitor, pt.x, pt.y, edge_px);
        }
        false
    }

    #[cfg(not(windows))]
    {
        let _ = (monitor, edge_px);
        false
    }
}

/// Sends a universal Windows media or volume virtual key press via `SendInput`.
pub fn send_media_key(kind: MediaKey) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
            VK_MEDIA_PLAY_PAUSE, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
        };

        let vk: VIRTUAL_KEY = match kind {
            MediaKey::PlayPause => VK_MEDIA_PLAY_PAUSE,
            MediaKey::VolumeMute => VK_VOLUME_MUTE,
            MediaKey::VolumeUp => VK_VOLUME_UP,
            MediaKey::VolumeDown => VK_VOLUME_DOWN,
        };

        let down = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    ..Default::default()
                },
            },
        };
        let up = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        };
        let inputs = [down, up];
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }

    #[cfg(not(windows))]
    {
        let _ = kind;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKey {
    PlayPause,
    VolumeMute,
    VolumeUp,
    VolumeDown,
}

/// Enables or disables launching `dock-app` at Windows sign-in (`HKCU\...\Run`).
pub fn set_start_with_windows(enabled: bool) {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::w;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
            KEY_SET_VALUE, REG_SZ,
        };

        let mut hkey = HKEY::default();
        let subkey = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_SET_VALUE, &mut hkey).is_err() {
            return;
        }

        let value_name = w!("Windows11Dock");
        if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let quoted = format!("\"{}\"", exe.display());
                let wide: Vec<u16> = std::ffi::OsStr::new(&quoted)
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let bytes = std::slice::from_raw_parts(
                    wide.as_ptr() as *const u8,
                    wide.len() * std::mem::size_of::<u16>(),
                );
                let _ = RegSetValueExW(hkey, value_name, Some(0), REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(hkey, value_name);
        }

        let _ = RegCloseKey(hkey);
    }

    #[cfg(not(windows))]
    {
        let _ = enabled;
    }
}

/// Locks the Windows session (`LockWorkStation`).
pub fn lock_workstation() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Shutdown::LockWorkStation;
        let _ = LockWorkStation();
    }
}

/// Sends a single key press or release with proper hardware scan code and extended flag.
#[cfg(windows)]
fn send_vk(vk: u16, up: bool, extended: bool) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY,
    };

    let mut flags = KEYBD_EVENT_FLAGS(0);
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 };
    let input = [INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }];
    unsafe {
        SendInput(&input, std::mem::size_of::<INPUT>() as i32) == 1
    }
}

/// Sends a Windows-key shortcut (`Win + key_vk`) with `KEYEVENTF_EXTENDEDKEY` and tight 8ms spacing
/// for crisp, near-instant shell response.
#[cfg(windows)]
fn send_win_chord(key_vk: u16) -> bool {
    use std::time::Duration;
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN;

    if !send_vk(VK_LWIN.0, false, true) {
        return false;
    }
    std::thread::sleep(Duration::from_millis(8));
    let pressed = send_vk(key_vk, false, false);
    std::thread::sleep(Duration::from_millis(8));
    let released = pressed && send_vk(key_vk, true, false);
    std::thread::sleep(Duration::from_millis(8));
    send_vk(VK_LWIN.0, true, true) && released
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy)]
enum TaskbarUiaTarget {
    Start,
    Search,
    HiddenTrayOverflow,
    PixPin,
    InputIndicator,
    NotificationCenter,
}

#[cfg(any(windows, test))]
impl TaskbarUiaTarget {
    // Prefer stable identifiers. SystemTrayIcon alone also describes arbitrary apps.
    fn rank(self, id: &str, name: &str) -> u8 {
        let label = name.trim().to_ascii_lowercase();
        match self {
            Self::Start if id == "StartButton" => 2,
            Self::Search if matches!(id, "SearchButton" | "SearchBox") => 2,
            Self::HiddenTrayOverflow if matches!(id,
                "OverflowButton" | "SystemTray.ShowHiddenIconsButton" | "1502") => 2,
            Self::PixPin if matches!(id, "" | "SystemTrayIcon") && label.contains("pixpin") => 2,
            Self::InputIndicator if matches!(id,
                "InputIndicator" | "SystemTray.InputIndicator" | "TrayInputIndicator") => 2,
            Self::NotificationCenter if matches!(id,
                "ClockButton" | "NotificationCenterButton" | "SystemTray.ClockButton") => 2,
            Self::Start if id.is_empty() && matches!(label.as_str(), "开始" | "開始" | "start") => 1,
            Self::Search if id.is_empty() && matches!(label.as_str(), "搜索" | "搜尋" | "search") => 1,
            Self::HiddenTrayOverflow if matches!(id, "" | "SystemTrayIcon")
                && matches!(label.as_str(), "显示隐藏的图标" | "显示隐藏图标" | "顯示隱藏的圖示"
                    | "顯示隱藏圖示" | "show hidden icons" | "hidden icons menu"
                    | "隐藏的图标菜单" | "隱藏的圖示功能表") => 1,
            Self::InputIndicator if matches!(id, "" | "SystemTrayIcon")
                && (label.contains("输入指示器")
                    || label.contains("輸入指示器")
                    || label.contains("input indicator")
                    || label.contains("语言")
                    || label.contains("键盘布局")) => 1,
            Self::NotificationCenter if matches!(id, "" | "SystemTrayIcon")
                && (label.contains("通知中心")
                    || label.contains("系统时钟")
                    || label.contains("系統時鐘")
                    || label.contains("notification center")
                    || label.contains("system clock")) => 1,
            _ => 0,
        }
    }
}

#[test]
fn shell_targets_reject_unrelated_tray_apps() {
    use TaskbarUiaTarget::*;
    assert_eq!(HiddenTrayOverflow.rank("SystemTrayIcon", "Hidden VPN"), 0);
    assert_eq!(HiddenTrayOverflow.rank("SystemTrayIcon", "Search"), 0);
    assert_eq!(HiddenTrayOverflow.rank("SystemTrayIcon", "显示隐藏的图标"), 1);
    assert_eq!(HiddenTrayOverflow.rank("OverflowButton", ""), 2);
    assert_eq!(PixPin.rank("SystemTrayIcon", "PixPin"), 2);
    assert_eq!(PixPin.rank("SystemTrayIcon", "PixPin 截图"), 2);
    assert_eq!(PixPin.rank("SystemTrayIcon", "Hidden VPN"), 0);
    assert_eq!(InputIndicator.rank("SystemTrayIcon", "托盘输入指示器"), 1);
    assert_eq!(InputIndicator.rank("SystemTrayIcon", "Hidden VPN"), 0);
    assert_eq!(NotificationCenter.rank("SystemTrayIcon", "系统时钟, 23:17"), 1);
    assert_eq!(NotificationCenter.rank("ClockButton", ""), 2);
    assert_eq!(Search.rank("", "搜索"), 1);
    assert_eq!(Search.rank("StartButton", "Search"), 0);
    assert_eq!(Start.rank("StartButton", ""), 2);
}

/// Invoke Explorer's own controls without sending input to the foreground application.
#[cfg(windows)]
fn invoke_shell_tray_button(
    tray_hwnd: windows::Win32::Foundation::HWND,
    target: TaskbarUiaTarget,
) -> bool {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
        IUIAutomationTogglePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
        UIA_ControlTypePropertyId, UIA_EditControlTypeId, UIA_InvokePatternId, UIA_TogglePatternId,
    };

    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return false;
        }
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe { CoUninitialize() }
            }
        }
        let _apartment = Apartment;
        let result = (|| -> bool {
            let Ok(uia) = CoCreateInstance::<_, IUIAutomation>(
                &CUIAutomation,
                None,
                CLSCTX_INPROC_SERVER,
            ) else {
                return false;
            };
            let Ok(root) = uia.ElementFromHandle(tray_hwnd) else {
                return false;
            };
            let Ok(btn_cond) = uia.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ButtonControlTypeId.0 as i32),
            ) else {
                return false;
            };
            let btn_cond = if matches!(target, TaskbarUiaTarget::Search) {
                uia.CreatePropertyCondition(UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_EditControlTypeId.0))
                    .and_then(|edit| uia.CreateOrCondition(&btn_cond, &edit))
                    .unwrap_or(btn_cond)
            } else {
                btn_cond
            };
            let Ok(buttons) = root.FindAll(TreeScope_Descendants, &btn_cond) else {
                return false;
            };
            let count = buttons.Length().unwrap_or(0);

            let mut fallback_el: Option<IUIAutomationElement> = None;
            let mut best_el: Option<IUIAutomationElement> = None;

            for i in 0..count {
                let Ok(el) = buttons.GetElement(i) else {
                    continue;
                };
                let auto_id = el
                    .CurrentAutomationId()
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let name = el
                    .CurrentName()
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                if !el.CurrentIsEnabled().is_ok_and(|v| v.as_bool()) {
                    continue;
                }
                match target.rank(&auto_id, &name) {
                    2 => {
                        best_el = Some(el);
                        break;
                    }
                    1 if fallback_el.is_none() => fallback_el = Some(el),
                    _ => {}
                }
            }

            let Some(el) = best_el.or(fallback_el) else {
                return false;
            };
            if let Ok(invoke) =
                el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            {
                if invoke.Invoke().is_ok() {
                    return true;
                }
            }
            if let Ok(toggle) =
                el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            {
                if toggle.Toggle().is_ok() {
                    return true;
                }
            }
            matches!(target, TaskbarUiaTarget::Search)
                && el.CurrentControlType().ok() == Some(UIA_EditControlTypeId)
                && el.SetFocus().is_ok()
        })();

        result
    }
}

// Only serialize style changes, never hold this lock across UIA or sleeps.
#[cfg(windows)]
static TRAY_STYLE: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Store rollback data on the HWND before mutating it. The watchdog can recover it
// even if the process aborts. Zero flags mean we added WS_EX_LAYERED ourselves.
#[cfg(any(windows, test))]
fn layer_marker(flags: u32, alpha: u8) -> usize {
    0x57440000 | ((flags as usize) << 8) | alpha as usize
}

#[cfg(any(windows, test))]
fn original_layer(marker: usize) -> Option<(u32, u8)> {
    (marker & !0x3ff == 0x57440000).then_some((((marker >> 8) & 3) as u32, marker as u8))
}

#[test]
fn tray_marker_preserves_alpha_and_distinguishes_unmanaged_windows() {
    assert_eq!(original_layer(0), None);
    assert_eq!(original_layer(1), None);
    for flags in 0..=3 {
        for alpha in [0, 1, 128, 255] {
            assert_eq!(original_layer(layer_marker(flags, alpha)), Some((flags, alpha)));
        }
    }
}

#[cfg(windows)]
const WAKE_PROP: windows::core::PCWSTR = windows::core::w!("Windows11Dock.TrayLayer.v1");

#[cfg(windows)]
pub(crate) unsafe fn restore_tray_layer(hwnd: windows::Win32::Foundation::HWND) {
    let _style = TRAY_STYLE.lock().unwrap_or_else(|e| e.into_inner());
    rollback_layer(hwnd);
}

#[cfg(windows)]
unsafe fn rollback_layer(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let Some((old_flags, old_alpha)) = original_layer(GetPropW(hwnd, WAKE_PROP).0 as usize) else {
        return;
    };
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let bit = WS_EX_LAYERED.0 as isize;
    if style & bit != 0 {
        let mut key = COLORREF(0);
        let mut alpha = 255;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        let readable = GetLayeredWindowAttributes(
            hwnd, Some(&mut key), Some(&mut alpha), Some(&mut flags),
        ).is_ok();
        // Do not overwrite a new opacity chosen by another taskbar utility.
        if !readable || (alpha == 0 && flags.0 == (old_flags | LWA_ALPHA.0)) {
            if old_flags == 0 {
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
                // Preserve unrelated style changes made while Explorer was awake.
                let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                if current & bit != 0 {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, current & !bit);
                }
                if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & bit != 0 {
                    return;
                }
            } else if SetLayeredWindowAttributes(
                hwnd, key, old_alpha, LAYERED_WINDOW_ATTRIBUTES_FLAGS(old_flags),
            ).is_err() {
                tracing::warn!("could not restore Explorer opacity");
                return;
            }
        }
    }
    let _ = RemovePropW(hwnd, WAKE_PROP);
}

#[cfg(windows)]
struct InvisibleTrayWake {
    tray_hwnd: windows::Win32::Foundation::HWND,
    active: bool,
}

#[cfg(windows)]
impl InvisibleTrayWake {
    unsafe fn acquire(tray_hwnd: windows::Win32::Foundation::HWND) -> Self {
        let _style = TRAY_STYLE.lock().unwrap_or_else(|e| e.into_inner());
        Self { tray_hwnd, active: Self::begin(tray_hwnd) }
    }

    unsafe fn begin(hwnd: windows::Win32::Foundation::HWND) -> bool {
        use windows::Win32::Foundation::{COLORREF, HANDLE};
        use windows::Win32::UI::WindowsAndMessaging::*;
        if !crate::taskbar::manages_tray() || IsWindowVisible(hwnd).as_bool()
            || !GetPropW(hwnd, WAKE_PROP).0.is_null()
        {
            return false;
        }
        use windows::Win32::Foundation::{GetLastError, SetLastError, ERROR_SUCCESS};
        SetLastError(ERROR_SUCCESS);
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if style == 0 && GetLastError() != ERROR_SUCCESS {
            return false;
        }
        let bit = WS_EX_LAYERED.0 as isize;
        let mut key = COLORREF(0);
        let mut alpha = 255;
        let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
        if style & bit != 0 {
            // UpdateLayeredWindow surfaces may have no readable constant alpha.
            // Leave them untouched and try UIA on the hidden window instead.
            if GetLayeredWindowAttributes(
                hwnd, Some(&mut key), Some(&mut alpha), Some(&mut flags),
            ).is_err() || !(1..=3).contains(&flags.0) {
                return false;
            }
        }
        let marker = HANDLE(layer_marker(flags.0, alpha) as *mut _);
        if SetPropW(hwnd, WAKE_PROP, Some(marker)).is_err() {
            return false;
        }
        if style & bit == 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | bit);
        }
        if GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & bit == 0
            || SetLayeredWindowAttributes(hwnd, key, 0, flags | LWA_ALPHA).is_err()
            || !crate::taskbar::manages_tray()
        {
            rollback_layer(hwnd);
            return false;
        }
        let _ = ShowWindow(hwnd, SW_SHOWNA);
        true
    }

    fn was_hidden(&self) -> bool {
        self.active
    }
}

#[cfg(windows)]
impl Drop for InvisibleTrayWake {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let _style = TRAY_STYLE.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{GetPropW, ShowWindow, SW_HIDE};
            if original_layer(GetPropW(self.tray_hwnd, WAKE_PROP).0 as usize).is_none() {
                return;
            }
            if crate::taskbar::manages_tray() {
                let _ = ShowWindow(self.tray_hwnd, SW_HIDE);
            }
            rollback_layer(self.tray_hwnd);
        }
    }
}

/// Triggers Windows 11 Start Menu instantaneously via extended `VK_LWIN` (~8ms, zero taskbar wake),
/// falling back to zero-flash UI Automation only if foreground focus did not change (e.g. Admin UIPI).
pub fn open_start_menu() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-start".into())
            .spawn(|| unsafe {
                use std::time::Duration;
                use windows::core::{w, PCWSTR};
                use windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN;
                use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetForegroundWindow};

                let prev_fg = GetForegroundWindow();
                let fast_ok = if send_vk(VK_LWIN.0, false, true) {
                    std::thread::sleep(Duration::from_millis(8));
                    send_vk(VK_LWIN.0, true, true)
                } else {
                    false
                };
                if fast_ok {
                    std::thread::sleep(Duration::from_millis(65));
                    if GetForegroundWindow() != prev_fg {
                        return;
                    }
                }

                // Fallback for elevated/Admin foreground windows where UIPI blocks SendInput.

                let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() else {
                    return;
                };
                let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
                let _wake = primary_tray.map(|h| InvisibleTrayWake::acquire(h));
                if _wake.as_ref().is_some_and(|w| w.was_hidden()) {
                    std::thread::sleep(Duration::from_millis(15));
                }
                if let Some(tray_hwnd) = primary_tray {
                    let _ = invoke_shell_tray_button(tray_hwnd, TaskbarUiaTarget::Start);
                }
                std::thread::sleep(Duration::from_millis(50));
            });
    }
}

/// Fast-path Windows shell chord (`Win + key_vk`) with ~24ms response and zero taskbar wake;
/// only falls back to zero-flash `InvisibleTrayWake` + UIA when UIPI blocks `SendInput`.
#[cfg(windows)]
fn send_shell_chord_fast_or_uia(key_vk: u16, uia_target: Option<TaskbarUiaTarget>) {
    use std::time::Duration;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetForegroundWindow, SetForegroundWindow,
    };

    unsafe {
        let prev_fg = GetForegroundWindow();
        if send_win_chord(key_vk) {
            std::thread::sleep(Duration::from_millis(80));
            if GetForegroundWindow() != prev_fg {
                return;
            }
        }

        let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() else {
            return;
        };
        let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
        let _wake = primary_tray.map(|h| InvisibleTrayWake::acquire(h));
        if _wake.as_ref().is_some_and(|w| w.was_hidden()) {
            std::thread::sleep(Duration::from_millis(15));
        }
        let mut invoked = false;
        if let Some(tray_hwnd) = primary_tray {
            if let Some(target) = uia_target {
                invoked = invoke_shell_tray_button(tray_hwnd, target);
            }
            if !invoked {
                let _ = SetForegroundWindow(tray_hwnd);
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        if !invoked {
            let _ = send_win_chord(key_vk);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

/// Helper that invisibly wakes `Shell_TrayWnd` (at alpha=0, zero flash) and invokes a UIA target
/// first (ideal for flyouts like `InputIndicator`), falling back to `Win + key_vk`.
#[cfg(windows)]
fn send_shell_chord_with_tray_wake(key_vk: u16, wait_ms: u64, uia_target: Option<TaskbarUiaTarget>) {
    use std::time::Duration;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow};

    let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() else { return };
    unsafe {
        let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
        let _wake = primary_tray.map(|h| InvisibleTrayWake::acquire(h));
        if _wake.as_ref().is_some_and(|w| w.was_hidden()) {
            std::thread::sleep(Duration::from_millis(15));
        }
        let mut invoked = false;
        if let Some(tray_hwnd) = primary_tray {
            if let Some(target) = uia_target {
                invoked = invoke_shell_tray_button(tray_hwnd, target);
            }
            if !invoked {
                let _ = SetForegroundWindow(tray_hwnd);
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        if !invoked {
            send_win_chord(key_vk);
        }
        std::thread::sleep(Duration::from_millis(wait_ms));
    }
}

/// Opens Windows 11 Search instantaneously via `Win + S` with zero-flash UIA fallback.
pub fn open_windows_search() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-search".into())
            .spawn(|| send_shell_chord_fast_or_uia(b'S' as u16, Some(TaskbarUiaTarget::Search)));
    }
}

/// Triggers PixPin quick screenshot:
/// 1. Primary: invokes PixPin's own pinned tray icon via zero-flash UI Automation (`Shell_TrayWnd`).
/// 2. Secondary: invokes `PixPin.exe 截图` from standard Windows installation locations (or PATH).
/// 3. Tertiary: sends PixPin's default screenshot chord (`Ctrl + 1`).
pub fn trigger_pixpin_screenshot() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-pixpin-shot".into())
            .spawn(|| unsafe {
                use std::path::PathBuf;
                use std::process::Command;
                use std::time::Duration;
                use windows::core::{w, PCWSTR};
                use windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL;
                use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

                // 1. Try invoking PixPin's native tray button directly via zero-flash UIA.
                let mut triggered = false;
                if let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() {
                    let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
                    let _wake = primary_tray.map(|h| InvisibleTrayWake::acquire(h));
                    if _wake.as_ref().is_some_and(|w| w.was_hidden()) {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if let Some(tray_hwnd) = primary_tray {
                        triggered = invoke_shell_tray_button(tray_hwnd, TaskbarUiaTarget::PixPin);
                    }
                    if triggered {
                        std::thread::sleep(Duration::from_millis(80));
                    }
                }
                if triggered {
                    return;
                }

                // 2. Try PixPin's official CLI screenshot trigger (`PixPin.exe 截图`).
                let mut candidates: Vec<PathBuf> = Vec::new();
                if let Ok(local) = std::env::var("LOCALAPPDATA") {
                    candidates.push(PathBuf::from(&local).join("PixPin").join("PixPin.exe"));
                    candidates.push(
                        PathBuf::from(&local)
                            .join("Programs")
                            .join("PixPin")
                            .join("PixPin.exe"),
                    );
                }
                if let Ok(pf) = std::env::var("ProgramFiles") {
                    candidates.push(PathBuf::from(pf).join("PixPin").join("PixPin.exe"));
                }
                if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
                    candidates.push(PathBuf::from(pf86).join("PixPin").join("PixPin.exe"));
                }
                candidates.push(PathBuf::from(r"D:\PixPin\PixPin.exe"));

                for exe in candidates {
                    if exe.exists() && Command::new(&exe).arg("截图").spawn().is_ok() {
                        return;
                    }
                }
                if Command::new("PixPin.exe").arg("截图").spawn().is_ok() {
                    return;
                }

                // 3. Fallback: PixPin default Windows screenshot shortcut (`Ctrl + 1`).
                if send_vk(VK_CONTROL.0, false, false) {
                    std::thread::sleep(Duration::from_millis(20));
                    let _ = send_vk(b'1' as u16, false, false);
                    std::thread::sleep(Duration::from_millis(25));
                    let _ = send_vk(b'1' as u16, true, false);
                    std::thread::sleep(Duration::from_millis(20));
                    let _ = send_vk(VK_CONTROL.0, true, false);
                }
            });
    }
}

/// Opens Windows 11 Quick Link Menu (`Win + X`, the authentic Start button right-click menu)
/// instantaneously with zero taskbar flash.
pub fn open_winx_menu() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-winx".into())
            .spawn(|| send_shell_chord_fast_or_uia(b'X' as u16, None));
    }
}

/// Opens Windows 11 native Input Method / Language Switcher flyout via UI Automation
/// (`InputIndicator`) with `Win + Space` fallback (zero taskbar flash).
pub fn open_input_method_switcher() {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::VK_SPACE;
        let _ = std::thread::Builder::new()
            .name("dock-shell-ime".into())
            .spawn(|| {
                send_shell_chord_with_tray_wake(
                    VK_SPACE.0,
                    80,
                    Some(TaskbarUiaTarget::InputIndicator),
                )
            });
    }
}

/// Opens Windows 11 Calendar & Notification Center instantaneously via `Win + N` with UIA fallback.
pub fn open_notification_center() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-notify".into())
            .spawn(|| {
                send_shell_chord_fast_or_uia(
                    b'N' as u16,
                    Some(TaskbarUiaTarget::NotificationCenter),
                )
            });
    }
}

/// Toggles Windows 11's native Hidden System Tray Icons overflow flyout
/// (`TopLevelWindowForOverflowXamlIsland`) positioned cleanly above `(anchor_screen_x, anchor_screen_y)`.
/// Wakes `Shell_TrayWnd` at 0% opacity (zero visual taskbar flash) and invokes the chevron via UIA.
pub fn toggle_hidden_tray_overflow(anchor_screen_x: i32, anchor_screen_y: i32) {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-tray-overflow".into())
            .spawn(move || unsafe {
                use std::time::Duration;
                use windows::core::{w, PCWSTR};
                use windows::Win32::Foundation::{HWND, RECT};
                use windows::Win32::UI::Input::KeyboardAndMouse::VK_SPACE;
                use windows::Win32::UI::WindowsAndMessaging::{
                    FindWindowW, GetForegroundWindow, GetWindowRect, IsWindowVisible,
                    SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync, HWND_TOPMOST,
                    SWP_NOSIZE, SW_HIDE, SW_SHOW,
                };

                let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() else { return };
                let overflow_class = w!("TopLevelWindowForOverflowXamlIsland");

                let position_overflow = |overflow: HWND| {
                    let mut rc = RECT::default();
                    if GetWindowRect(overflow, &mut rc).is_ok() {
                        let w = rc.right.saturating_sub(rc.left).max(120);
                        let h = rc.bottom.saturating_sub(rc.top).max(80);
                        let mut left = anchor_screen_x.saturating_sub(w / 2);
                        let mut top = anchor_screen_y.saturating_sub(h).saturating_sub(38);
                        for m in enumerate_monitors() {
                            let right = m.left.saturating_add(m.width);
                            let bottom = m.top.saturating_add(m.height);
                            if (m.left..right).contains(&anchor_screen_x)
                                && (m.top..bottom).contains(&anchor_screen_y)
                            {
                                left = left.clamp(m.left, right.saturating_sub(w).max(m.left));
                                top = top.clamp(m.top, bottom.saturating_sub(h).max(m.top));
                                break;
                            }
                        }
                        let _ = SetWindowPos(
                            overflow,
                            Some(HWND_TOPMOST),
                            left,
                            top,
                            0,
                            0,
                            SWP_NOSIZE,
                        );
                    }
                    let _ = SetForegroundWindow(overflow);
                };

                // 1. If the overflow popup already exists and is visible, close it cleanly.
                //    If it exists while hidden, pre-position it above our Dock so it never
                //    flashes in the bottom-right corner on show!
                if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                    if IsWindowVisible(overflow).as_bool() {
                        let _ = ShowWindow(overflow, SW_HIDE);
                        return;
                    }
                    let mut rc = RECT::default();
                    if GetWindowRect(overflow, &mut rc).is_ok() {
                        let w = rc.right.saturating_sub(rc.left).max(120);
                        let h = rc.bottom.saturating_sub(rc.top).max(80);
                        let mut left = anchor_screen_x.saturating_sub(w / 2);
                        let mut top = anchor_screen_y.saturating_sub(h).saturating_sub(38);
                        for m in enumerate_monitors() {
                            let right = m.left.saturating_add(m.width);
                            let bottom = m.top.saturating_add(m.height);
                            if (m.left..right).contains(&anchor_screen_x)
                                && (m.top..bottom).contains(&anchor_screen_y)
                            {
                                left = left.clamp(m.left, right.saturating_sub(w).max(m.left));
                                top = top.clamp(m.top, bottom.saturating_sub(h).max(m.top));
                                break;
                            }
                        }
                        let _ = SetWindowPos(
                            overflow,
                            Some(HWND_TOPMOST),
                            left,
                            top,
                            0,
                            0,
                            SWP_NOSIZE,
                        );
                    }
                }

                // 2. Invisibly wake Shell_TrayWnd (alpha=0) so its XAML Island chevron is live with zero flash.
                let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
                let wake = primary_tray.map(|h| InvisibleTrayWake::acquire(h));
                let was_hidden = wake.as_ref().is_some_and(|w| w.was_hidden());
                if was_hidden {
                    std::thread::sleep(Duration::from_millis(15));
                }

                // 3. Primary strategy: invoke the hidden-icons chevron directly via UI Automation.
                let mut invoked = primary_tray
                    .map(|h| invoke_shell_tray_button(h, TaskbarUiaTarget::HiddenTrayOverflow))
                    .unwrap_or(false);

                // 4. Fallback strategy: focus invisible tray and send extended Win+B -> Space.
                if !invoked {
                    if let Some(tray_hwnd) = primary_tray {
                        let _ = SetForegroundWindow(tray_hwnd);
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    let sent = send_win_chord(b'B' as u16);
                    std::thread::sleep(Duration::from_millis(50));
                    // Never send a stray Space to an app if Explorer did not take focus.
                    if sent
                        && primary_tray == Some(GetForegroundWindow())
                        && send_vk(VK_SPACE.0, false, false)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                        invoked = send_vk(VK_SPACE.0, true, false);
                    }
                }

                // 5. High-frequency 5ms poll so TopLevelWindowForOverflowXamlIsland is moved above
                //    our Dock BEFORE the next 60Hz DWM frame can paint it in the bottom-right corner!
                let mut opened = false;
                if invoked {
                    for _ in 0..60 {
                        std::thread::sleep(Duration::from_millis(5));
                        if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                            if IsWindowVisible(overflow).as_bool() {
                                position_overflow(overflow);
                                opened = true;
                                break;
                            }
                        }
                    }
                }

                // 6. Last-resort fallback: if TopLevelWindowForOverflowXamlIsland exists but stayed hidden,
                //    kickstart it with ShowWindowAsync and position it cleanly above our Dock.
                if !opened {
                    if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                        let _ = ShowWindowAsync(overflow, SW_SHOW);
                        std::thread::sleep(Duration::from_millis(25));
                        opened = IsWindowVisible(overflow).as_bool();
                        if opened {
                            position_overflow(overflow);
                        }
                    }
                }

                // 7. Re-hide native Shell_TrayWnd (still at alpha=0) while preserving the open overflow flyout.
                if was_hidden {
                    std::thread::sleep(Duration::from_millis(25));
                }
                drop(wake);
                if was_hidden && opened {
                    if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                        if !IsWindowVisible(overflow).as_bool() {
                            let _ = ShowWindow(overflow, SW_SHOW);
                            position_overflow(overflow);
                        }
                    }
                }
            });
    }

    #[cfg(not(windows))]
    {
        let _ = (anchor_screen_x, anchor_screen_y);
    }
}

/// Returns the monitor bounds currently containing the mouse cursor (for `MultiMonitorMode::FollowCursor`).
pub fn monitor_at_cursor() -> Option<crate::MonitorRect> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return None;
        }
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let rc = info.rcMonitor;
            return Some(crate::MonitorRect {
                left: rc.left,
                top: rc.top,
                width: rc.right - rc.left,
                height: rc.bottom - rc.top,
            });
        }
        None
    }

    #[cfg(not(windows))]
    {
        None
    }
}

/// Enumerates all active display monitors on Windows 11.
pub fn enumerate_monitors() -> Vec<crate::MonitorRect> {
    #[cfg(windows)]
    unsafe {
        use windows::core::BOOL;
        use windows::Win32::Foundation::{LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };

        unsafe extern "system" fn monitor_proc(
            hmon: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let out = &mut *(lparam.0 as *mut Vec<crate::MonitorRect>);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let rc = info.rcMonitor;
                out.push(crate::MonitorRect {
                    left: rc.left,
                    top: rc.top,
                    width: rc.right - rc.left,
                    height: rc.bottom - rc.top,
                });
            }
            BOOL(1)
        }

        let mut list = Vec::new();
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(monitor_proc),
            LPARAM(&mut list as *mut Vec<crate::MonitorRect> as isize),
        );
        list
    }

    #[cfg(not(windows))]
    {
        vec![crate::window::primary_monitor_rect()]
    }
}
