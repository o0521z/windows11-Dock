//! Controls visibility of the native Windows 11 taskbar (`Shell_TrayWnd` and
//! `Shell_SecondaryTrayWnd`), including anti-resurrection enforcement after
//! Start menu activation, lock/unlock, display reconnect, or `explorer.exe` restart.
//!
//! Always pair `TaskbarGuard::hide()` with launching `dock-watchdog` so an
//! unexpected crash or termination still restores the user's taskbar.

use tracing::info;

/// RAII guard that hides the Windows taskbar on creation, suppresses accidental
/// system resurrection while active, and restores it cleanly on `Drop`.
pub struct TaskbarGuard {
    hidden: bool,
}

impl TaskbarGuard {
    pub fn hide() -> Self {
        set_native_taskbar_visible(false);
        Self { hidden: true }
    }

    /// Re-hides primary/secondary Windows 11 taskbars if Windows unexpectedly showed them again.
    /// Returns `true` if any resurrected taskbar was re-hidden.
    pub fn ensure_hidden(&self) -> bool {
        if !self.hidden {
            return false;
        }
        enforce_native_taskbar_hidden()
    }

    pub fn restore(mut self) {
        if self.hidden {
            set_native_taskbar_visible(true);
            self.hidden = false;
        }
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        if self.hidden {
            set_native_taskbar_visible(true);
            self.hidden = false;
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

