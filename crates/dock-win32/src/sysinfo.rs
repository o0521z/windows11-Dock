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

/// Sends a Windows-key shortcut (`Win + key_vk`) via `SendInput`.
#[cfg(windows)]
fn send_win_chord(key_vk: u16) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
        VK_LWIN,
    };

    let make = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                ..Default::default()
            },
        },
    };

    let inputs = [
        make(VK_LWIN, false),
        make(VIRTUAL_KEY(key_vk), false),
        make(VIRTUAL_KEY(key_vk), true),
        make(VK_LWIN, true),
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Triggers Windows 11 Start Menu (`VK_LWIN`).
pub fn open_start_menu() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LWIN,
        };
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_LWIN,
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VK_LWIN,
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
        ];
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Helper that momentarily reveals `Shell_TrayWnd` (if hidden) while firing a Windows Shell chord.
#[cfg(windows)]
fn send_shell_chord_with_tray_wake(key_vk: u16, wait_ms: u64) {
    use std::time::Duration;
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOWNA,
    };

    unsafe {
        let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
        let was_hidden = primary_tray
            .map(|h| !IsWindowVisible(h).as_bool())
            .unwrap_or(false);
        if let Some(tray_hwnd) = primary_tray {
            if was_hidden {
                let _ = ShowWindow(tray_hwnd, SW_SHOWNA);
            }
        }
        send_win_chord(key_vk);
        std::thread::sleep(Duration::from_millis(wait_ms));
        if let Some(tray_hwnd) = primary_tray {
            if was_hidden {
                let _ = ShowWindow(tray_hwnd, SW_HIDE);
            }
        }
    }
}

/// Opens Windows 11 Search (`Win + S`) on a background thread so the UI loop never blocks
/// (avoiding the Windows blue busy cursor spinner).
pub fn open_windows_search() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-search".into())
            .spawn(|| send_shell_chord_with_tray_wake(b'S' as u16, 110));
    }
}

/// Opens Windows 11 Calendar & Notification Center (`Win + N`) without blocking the UI thread.
pub fn open_notification_center() {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-shell-notify".into())
            .spawn(|| send_shell_chord_with_tray_wake(b'N' as u16, 110));
    }
}

/// Toggles Windows 11's native Hidden System Tray Icons overflow flyout
/// (`TopLevelWindowForOverflowXamlIsland`) positioned cleanly above `(anchor_screen_x, anchor_screen_y)`.
/// Executes on a short-lived worker thread so sleeping for XAML realization never stalls the dock UI.
pub fn toggle_hidden_tray_overflow(anchor_screen_x: i32, anchor_screen_y: i32) {
    #[cfg(windows)]
    {
        let _ = std::thread::Builder::new()
            .name("dock-tray-overflow".into())
            .spawn(move || unsafe {
                use std::time::Duration;
                use windows::core::{w, PCWSTR};
                use windows::Win32::Foundation::RECT;
                use windows::Win32::UI::Input::KeyboardAndMouse::{
                    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
                    VK_SPACE,
                };
                use windows::Win32::UI::WindowsAndMessaging::{
                    FindWindowW, GetWindowRect, IsWindowVisible, SetForegroundWindow, SetWindowPos,
                    ShowWindow, HWND_TOPMOST, SWP_NOSIZE, SW_HIDE, SW_SHOW, SW_SHOWNA,
                };

                let overflow_class = w!("TopLevelWindowForOverflowXamlIsland");

                // 1. If the overflow popup already exists and is visible, close it cleanly.
                if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                    if IsWindowVisible(overflow).as_bool() {
                        let _ = ShowWindow(overflow, SW_HIDE);
                        return;
                    }
                }

                // 2. Temporarily reveal Shell_TrayWnd long enough for Windows 11's native Win+B -> Space
                //    to materialize and open the authentic XAML hidden-icons flyout with full right-click support.
                let primary_tray = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok();
                let was_hidden = primary_tray
                    .map(|h| !IsWindowVisible(h).as_bool())
                    .unwrap_or(false);

                if let Some(tray_hwnd) = primary_tray {
                    if was_hidden {
                        let _ = ShowWindow(tray_hwnd, SW_SHOWNA);
                    }
                }

                send_win_chord(b'B' as u16);
                std::thread::sleep(Duration::from_millis(60));

                let space_inputs = [
                    INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VK_SPACE,
                                ..Default::default()
                            },
                        },
                    },
                    INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VK_SPACE,
                                dwFlags: KEYEVENTF_KEYUP,
                                ..Default::default()
                            },
                        },
                    },
                ];
                let _ = SendInput(&space_inputs, std::mem::size_of::<INPUT>() as i32);

                // Wait briefly for Windows 11 XAML overflow island to materialize, then anchor it above our Dock.
                for _ in 0..8 {
                    std::thread::sleep(Duration::from_millis(35));
                    if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                        if IsWindowVisible(overflow).as_bool() {
                            let mut rc = RECT::default();
                            if GetWindowRect(overflow, &mut rc).is_ok() {
                                let w = (rc.right - rc.left).max(120);
                                let h = (rc.bottom - rc.top).max(80);
                                let left = (anchor_screen_x - w / 2).max(8);
                                let top = (anchor_screen_y - h - 26).max(8);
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
                            break;
                        }
                    }
                }

                // Re-hide native Shell_TrayWnd while leaving TopLevelWindowForOverflowXamlIsland open.
                if let Some(tray_hwnd) = primary_tray {
                    if was_hidden {
                        let _ = ShowWindow(tray_hwnd, SW_HIDE);
                    }
                }
                // Fallback: if overflow already existed but stayed hidden, show it directly.
                if let Ok(overflow) = FindWindowW(overflow_class, PCWSTR::null()) {
                    if !IsWindowVisible(overflow).as_bool() {
                        let _ = ShowWindow(overflow, SW_SHOW);
                        let _ = SetForegroundWindow(overflow);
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
