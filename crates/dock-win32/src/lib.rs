//! Thin, isolated `unsafe` boundary for Windows 11 Win32 / COM / DWM APIs.
//!
//! All other crates (`dock-core`, `dock-widgets`) remain 100% Safe Rust.
//! On non-Windows hosts (e.g. macOS/Linux dev machines), lightweight stubs compile cleanly
//! so `cargo test --workspace` always succeeds.

pub mod appbar;
pub mod backdrop;
pub mod events;
pub mod fullscreen;
pub mod icons;
pub mod launcher;
pub mod media;
pub mod menu;
pub mod sysinfo;
pub mod taskbar;
pub mod thumbnail;
pub mod tracker;
pub mod window;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Win32Error {
    #[error("Windows API error: {0}")]
    Api(String),
    #[error("operation requires Windows 11")]
    UnsupportedPlatform,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// Enables Per-Monitor V2 DPI awareness and initializes STA COM for Shell icon extraction.
pub fn init_platform() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

/// Launches an application executable or activates its existing window.
pub fn launch_or_activate(executable: &str, existing_hwnd: Option<u64>) -> Result<(), Win32Error> {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::{
            IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOWNORMAL,
        };

        if let Some(raw) = existing_hwnd {
            let hwnd = HWND(raw as *mut std::ffi::c_void);
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            return Ok(());
        }

        let wide: Vec<u16> = OsStr::new(executable)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let open: Vec<u16> = OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let _ = ShellExecuteW(
                None,
                PCWSTR(open.as_ptr()),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = (executable, existing_hwnd);
        Err(Win32Error::UnsupportedPlatform)
    }
}

