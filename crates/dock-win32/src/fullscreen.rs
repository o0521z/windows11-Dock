//! Fullscreen game / video and maximized application detection so the dock
//! steps aside automatically or collapses into a bottom-center wake bar.

/// Returns `true` when an exclusive D3D fullscreen game or fullscreen presentation is active.
pub fn is_fullscreen_app_active() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Shell::{
            SHQueryUserNotificationState, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        };

        // Never treat `QUNS_BUSY` as exclusive fullscreen: Windows reports `QUNS_BUSY` for
        // virtual-display streaming clients, screen recorders (PixPin), and desktop overlays.
        match SHQueryUserNotificationState() {
            Ok(state) => matches!(
                state,
                QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
            ),
            Err(_) => false,
        }
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns `true` when the active foreground user window on `dock_monitor` is maximized
/// (`IsZoomed`) or covers virtually the entire monitor (e.g. borderless fullscreen / browser F11).
///
/// Desktop shells, taskbars, hidden-tray flyouts, and our own dock/launcher windows are ignored.
pub fn is_foreground_maximized(dock_raw_hwnd: usize, dock_monitor: crate::MonitorRect) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetForegroundWindow, GetWindowRect, IsWindowVisible, IsZoomed,
        };

        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg.0 as usize == dock_raw_hwnd || !IsWindowVisible(fg).as_bool() {
            return false;
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(fg, &mut class_buf);
        if class_len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "TopLevelWindowForOverflowXamlIsland"
                    | "Windows11DockHostWindow"
                    | "Windows11DockAcrylicBackdrop"
                    | "Windows11DockQuickSearch"
                    | "Windows11DockSpotlight"
                    | "Windows11DockTrayDrawer"
                    | "Windows11DockClockPopup"
                    | "Windows11DockImeSwitcherPopup"
                    | "Windows11DockDockTooltipPopup"
                    | "Windows11DockPreviewPopup"
            ) {
                return false;
            }
        }

        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut info).as_bool() {
            return false;
        }
        // Only collapse the dock when the maximized window actually occupies the dock's monitor.
        if info.rcMonitor.left != dock_monitor.left || info.rcMonitor.top != dock_monitor.top {
            return false;
        }

        if IsZoomed(fg).as_bool() {
            return true;
        }

        // Also detect borderless fullscreen apps (e.g. F11 browser, video players, borderless games)
        // whose window rect fills >= 98% of their monitor width & height.
        let mut win_rc = RECT::default();
        if GetWindowRect(fg, &mut win_rc).is_err() {
            return false;
        }
        let m = info.rcMonitor;
        covers_axis(m.left, m.right, win_rc.left, win_rc.right)
            && covers_axis(m.top, m.bottom, win_rc.top, win_rc.bottom)
    }

    #[cfg(not(windows))]
    {
        let _ = (dock_raw_hwnd, dock_monitor);
        false
    }
}

#[cfg(any(windows, test))]
fn covers_axis(start: i32, end: i32, lo: i32, hi: i32) -> bool {
    let overlap = i64::from(end.min(hi)) - i64::from(start.max(lo));
    end > start && overlap * 100 >= (i64::from(end) - i64::from(start)) * 98
}

#[test]
fn coverage_counts_only_visible_overlap() {
    assert!(covers_axis(-1000, 0, -980, 0));
    assert!(!covers_axis(-1000, 0, -979, 21));
    assert!(covers_axis(0, 1920, i32::MIN, i32::MAX));
}
