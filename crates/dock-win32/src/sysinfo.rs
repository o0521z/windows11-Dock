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

/// Reads the exact local wall-clock time from Windows `GetLocalTime`.
pub fn local_clock_now() -> Option<LocalClock> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        let st = GetLocalTime();
        Some(LocalClock {
            hour: st.wHour as u8,
            minute: st.wMinute as u8,
            day: st.wDay as u8,
            weekday: (st.wDayOfWeek % 7) as u8,
        })
    }

    #[cfg(not(windows))]
    {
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
fn send_vk(vk: u16, up: bool, extended: bool) {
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
        let _ = SendInput(&input, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Sends a Windows-key shortcut (`Win + key_vk`) with `KEYEVENTF_EXTENDEDKEY` and clean spacing.
#[cfg(windows)]
fn send_win_chord(key_vk: u16) {
    use std::time::Duration;
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN;

    send_vk(VK_LWIN.0, false, true);
    std::thread::sleep(Duration::from_millis(25));
    send_vk(key_vk, false, false);
    std::thread::sleep(Duration::from_millis(25));
    send_vk(key_vk, true, false);
    std::thread::sleep(Duration::from_millis(20));
    send_vk(VK_LWIN.0, true, true);
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum TaskbarUiaTarget {
    Start,
    Search,
    HiddenTrayOverflow,
}

/// Invokes a native Windows 11 XAML taskbar button directly through Microsoft UI Automation
/// (`IUIAutomation`), which works reliably even when `Shell_TrayWnd` is hidden/auto-hidden
/// and even when an elevated (Administrator) window currently holds foreground focus.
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
        UIA_ControlTypePropertyId, UIA_InvokePatternId, UIA_TogglePatternId,
    };

    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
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
                let name_lower = name.to_ascii_lowercase();

                match target {
                    TaskbarUiaTarget::Start => {
                        if auto_id == "StartButton" {
                            best_el = Some(el);
                            break;
                        }
                    }
                    TaskbarUiaTarget::Search => {
                        if auto_id == "SearchButton"
                            || auto_id == "SearchBox"
                            || name == "搜索"
                            || name == "搜尋"
                            || name_lower == "search"
                        {
                            best_el = Some(el);
                            break;
                        }
                    }
                    TaskbarUiaTarget::HiddenTrayOverflow => {
                        let is_chevron_name = name.contains("隐藏")
                            || name.contains("隱藏")
                            || name_lower.contains("hidden")
                            || name_lower.contains("overflow")
                            || name_lower.contains("chevron");
                        if auto_id == "OverflowButton"
                            || auto_id == "SystemTray.ShowHiddenIconsButton"
                            || auto_id == "1502"
                            || is_chevron_name
                        {
                            best_el = Some(el);
                            break;
                        }
                        if auto_id == "SystemTrayIcon" && fallback_el.is_none() {
                            fallback_el = Some(el);
                        }
                    }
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
            false
        })();

        if com_ok {
            CoUninitialize();
        }
        result
    }
}

/// Triggers Windows 11 Start Menu via UI Automation with extended `VK_LWIN` fallback.
pub fn open_start_menu() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-start".into())
            .spawn(|| unsafe {
                use std::time::Duration;
                use windows::core::{w, PCWSTR};
                use windows::Win32::UI::Input::KeyboardAndMouse::VK_LWIN;
                use windows::Win32::UI::WindowsAndMessaging::{
                    FindWindowW, IsWindowVisible, ShowWindow, SW_SHOWNA,
                };

                let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() else {
                    return;
                };
                let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
                let was_hidden = primary_tray
                    .map(|h| !IsWindowVisible(h).as_bool())
                    .unwrap_or(false);
                let mut invoked = false;
                if let Some(tray_hwnd) = primary_tray {
                    if was_hidden {
                        let _ = ShowWindow(tray_hwnd, SW_SHOWNA);
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    invoked = invoke_shell_tray_button(tray_hwnd, TaskbarUiaTarget::Start);
                }
                if !invoked {
                    send_vk(VK_LWIN.0, false, true);
                    std::thread::sleep(Duration::from_millis(25));
                    send_vk(VK_LWIN.0, true, true);
                }
                std::thread::sleep(Duration::from_millis(160));
                if was_hidden {
                    crate::taskbar::finish_shell_wake();
                }
            });
    }
}

/// Helper that momentarily reveals `Shell_TrayWnd` (if hidden) while firing a Windows Shell chord.
#[cfg(windows)]
fn send_shell_chord_with_tray_wake(key_vk: u16, wait_ms: u64, uia_target: Option<TaskbarUiaTarget>) {
    use std::time::Duration;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_SHOWNA,
    };

    let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() else { return };
    unsafe {
        let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
        let was_hidden = primary_tray
            .map(|h| !IsWindowVisible(h).as_bool())
            .unwrap_or(false);
        let mut invoked = false;
        if let Some(tray_hwnd) = primary_tray {
            if was_hidden {
                let _ = ShowWindow(tray_hwnd, SW_SHOWNA);
                std::thread::sleep(Duration::from_millis(30));
            }
            if let Some(target) = uia_target {
                invoked = invoke_shell_tray_button(tray_hwnd, target);
            }
            if !invoked {
                let _ = SetForegroundWindow(tray_hwnd);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        if !invoked {
            send_win_chord(key_vk);
        }
        std::thread::sleep(Duration::from_millis(wait_ms));
        if was_hidden {
            crate::taskbar::finish_shell_wake();
        }
    }
}

/// Opens Windows 11 Search via UI Automation (`SearchButton`) with timed `Win + S` fallback.
pub fn open_windows_search() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-search".into())
            .spawn(|| {
                send_shell_chord_with_tray_wake(b'S' as u16, 220, Some(TaskbarUiaTarget::Search))
            });
    }
}

/// Opens Windows 11 Calendar & Notification Center (`Win + N`) without blocking the UI thread.
pub fn open_notification_center() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-notify".into())
            .spawn(|| send_shell_chord_with_tray_wake(b'N' as u16, 220, None));
    }
}

/// Toggles Windows 11's native Hidden System Tray Icons overflow flyout
/// (`TopLevelWindowForOverflowXamlIsland`) positioned cleanly above `(anchor_screen_x, anchor_screen_y)`.
/// Uses UI Automation (`IUIAutomation`) first so it works even when `Shell_TrayWnd` is hidden
/// or an elevated Administrator window has foreground focus, with `Win+B -> Space` fallback.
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
                    FindWindowW, GetWindowRect, IsWindowVisible, SetForegroundWindow, SetWindowPos,
                    ShowWindow, ShowWindowAsync, HWND_TOPMOST, SWP_NOSIZE, SW_HIDE, SW_SHOW,
                    SW_SHOWNA,
                };

                let Ok(_lease) = crate::taskbar::SHELL_WAKE.try_lock() else { return };
                let overflow_class = w!("TopLevelWindowForOverflowXamlIsland");

                let position_overflow = |overflow: HWND| {
                    let mut rc = RECT::default();
                    if GetWindowRect(overflow, &mut rc).is_ok() {
                        let w = (rc.right - rc.left).max(120);
                        let h = (rc.bottom - rc.top).max(80);
                        let left = (anchor_screen_x - w / 2).max(8);
                        let top = (anchor_screen_y - h - 24).max(8);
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
                if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                    if IsWindowVisible(overflow).as_bool() {
                        let _ = ShowWindow(overflow, SW_HIDE);
                        return;
                    }
                }

                // 2. Wake Shell_TrayWnd momentarily so its XAML Island chevron is live.
                let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
                let was_hidden = primary_tray
                    .map(|h| !IsWindowVisible(h).as_bool())
                    .unwrap_or(false);

                if let Some(tray_hwnd) = primary_tray {
                    if was_hidden {
                        let _ = ShowWindow(tray_hwnd, SW_SHOWNA);
                        std::thread::sleep(Duration::from_millis(35));
                    }
                }

                // 3. Primary strategy: invoke the hidden-icons chevron directly via UI Automation.
                let mut invoked = primary_tray
                    .map(|h| invoke_shell_tray_button(h, TaskbarUiaTarget::HiddenTrayOverflow))
                    .unwrap_or(false);

                // 4. Fallback strategy: focus tray and send extended Win+B -> Space.
                if !invoked {
                    if let Some(tray_hwnd) = primary_tray {
                        let _ = SetForegroundWindow(tray_hwnd);
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    send_win_chord(b'B' as u16);
                    std::thread::sleep(Duration::from_millis(80));
                    send_vk(VK_SPACE.0, false, false);
                    std::thread::sleep(Duration::from_millis(25));
                    send_vk(VK_SPACE.0, true, false);
                    invoked = true;
                }

                // 5. Wait for Windows 11's XAML overflow island to materialize, then anchor it above our Dock.
                let mut opened = false;
                if invoked {
                    for _ in 0..14 {
                        std::thread::sleep(Duration::from_millis(30));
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
                        std::thread::sleep(Duration::from_millis(45));
                        position_overflow(overflow);
                        opened = IsWindowVisible(overflow).as_bool();
                    }
                }

                // 7. Re-hide native Shell_TrayWnd while preserving the open overflow flyout.
                if was_hidden {
                    std::thread::sleep(Duration::from_millis(60));
                    crate::taskbar::finish_shell_wake();
                    if opened {
                        if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                            if !IsWindowVisible(overflow).as_bool() {
                                let _ = ShowWindow(overflow, SW_SHOW);
                                position_overflow(overflow);
                            }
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
