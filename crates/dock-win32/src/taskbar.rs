//! Controls visibility and work-area reclamation of the native Windows 11 taskbar
//! (`Shell_TrayWnd` and `Shell_SecondaryTrayWnd`), following proven techniques from
//! open-source Windows 11 dock/taskbar-hiding projects (TaskbarHider & Seelen-UI):
//!
//! 1. On startup hide, record whether the native taskbar was originally auto-hidden via
//!    `SHAppBarMessage(ABM_GETSTATE)`. If it was pinned, switch it to `ABS_AUTOHIDE`
//!    **once** (never in a loop, preventing `explorer.exe` instability) so Windows stops
//!    reserving the bottom ~48px band.
//! 2. Hide `Shell_TrayWnd` and `Shell_SecondaryTrayWnd` via `ShowWindow(SW_HIDE)`.
//! 3. Expand every monitor's desktop work area to full screen via
//!    `SystemParametersInfoW(SPI_SETWORKAREA, ..., SPIF_SENDCHANGE)` so maximized apps
//!    truly fill 100% of the display with zero bottom gap.
//! 4. On normal exit (`Drop`) or crash (`dock-watchdog --restore-pinned`), restore the
//!    original taskbar state cleanly.

use tracing::info;

/// RAII guard that hides the Windows taskbar on creation, reclaims full-screen work area,
/// suppresses accidental system resurrection while active, and restores cleanly on `Drop`.
pub struct TaskbarGuard {
    hidden: bool,
    restore_pinned: bool,
}

impl TaskbarGuard {
    pub fn hide() -> Self {
        let restore_pinned = !is_native_taskbar_autohide();
        if restore_pinned {
            set_native_taskbar_autohide(true);
        }
        set_native_taskbar_visible(false);
        expand_work_area_to_fullscreen();
        Self {
            hidden: true,
            restore_pinned,
        }
    }

    /// Re-hides primary/secondary Windows 11 taskbars if Windows unexpectedly showed them again.
    /// Never calls `ABM_SETSTATE` repeatedly (avoids crashing `explorer.exe`).
    /// Returns `true` if any resurrected taskbar was re-hidden.
    pub fn ensure_hidden(&self) -> bool {
        if !self.hidden {
            return false;
        }
        let rehidden = enforce_native_taskbar_hidden();
        if rehidden {
            expand_work_area_to_fullscreen();
        }
        rehidden
    }

    pub fn restore(mut self) {
        self.restore_inner();
    }

    fn restore_inner(&mut self) {
        if self.hidden {
            if self.restore_pinned {
                set_native_taskbar_autohide(false);
            }
            set_native_taskbar_visible(true);
            self.hidden = false;
        }
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        self.restore_inner();
    }
}

/// Returns `true` if the native Windows 11 taskbar is currently configured to auto-hide.
pub fn is_native_taskbar_autohide() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

        let hwnd = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            ..Default::default()
        };
        let state = SHAppBarMessage(ABM_GETSTATE, &mut abd);
        (state & (ABS_AUTOHIDE as usize)) != 0
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Switches the native Windows 11 taskbar auto-hide state once via `ABM_SETSTATE`.
/// Must only be called on startup hide or shutdown restore — never in a polling loop.
pub fn set_native_taskbar_autohide(enabled: bool) {
    info!(enabled, "updating native Windows taskbar auto-hide state");

    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::LPARAM;
        use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA};
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

        let hwnd = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).unwrap_or_default();
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            lParam: LPARAM(if enabled { ABS_AUTOHIDE as isize } else { 0 }),
            ..Default::default()
        };
        let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

/// Expands every active monitor's desktop work area to the full monitor bounds so maximized
/// windows fill 100% of the screen without leaving an empty gap where the Windows taskbar was.
pub fn expand_work_area_to_fullscreen() {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPIF_SENDCHANGE, SPI_SETWORKAREA,
        };

        for mon in crate::sysinfo::enumerate_monitors() {
            let mut rc = RECT {
                left: mon.left,
                top: mon.top,
                right: mon.left.saturating_add(mon.width),
                bottom: mon.top.saturating_add(mon.height),
            };
            let _ = SystemParametersInfoW(
                SPI_SETWORKAREA,
                0,
                Some((&mut rc as *mut RECT).cast::<c_void>()),
                SPIF_SENDCHANGE,
            );
        }
    }
}

/// Checks if any primary or secondary Windows 11 taskbar became visible and re-hides it.
pub fn enforce_native_taskbar_hidden() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE,
        };

        let mut rehidden = false;
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            if IsWindowVisible(primary).as_bool() {
                let _ = ShowWindow(primary, SW_HIDE);
                rehidden |= !IsWindowVisible(primary).as_bool();
            }
        }

        let mut seen = std::collections::HashSet::new();
        let mut cursor = None;
        while let Ok(secondary) =
            FindWindowExW(None, cursor, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            if !seen.insert(secondary.0) {
                break;
            }
            if IsWindowVisible(secondary).as_bool() {
                let _ = ShowWindow(secondary, SW_HIDE);
                rehidden |= !IsWindowVisible(secondary).as_bool();
            }
            cursor = Some(secondary);
        }
        rehidden
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Shows or hides both primary and secondary Windows 11 taskbars.
pub fn set_native_taskbar_visible(visible: bool) {
    info!(visible, "updating native Windows taskbar visibility");

    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, FindWindowW, ShowWindow, SW_HIDE, SW_SHOW,
        };

        let cmd = if visible { SW_SHOW } else { SW_HIDE };

        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            let _ = ShowWindow(primary, cmd);
        }

        let mut seen = std::collections::HashSet::new();
        let mut cursor = None;
        while let Ok(secondary) =
            FindWindowExW(None, cursor, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            if !seen.insert(secondary.0) {
                break;
            }
            let _ = ShowWindow(secondary, cmd);
            cursor = Some(secondary);
        }
    }
}
