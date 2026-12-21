//! Ultra-lightweight standalone watchdog process.
//!
//! Spawned by `dock-app` as `dock-watchdog --pid <main_pid>`.
//! Blocks with 0% CPU on `WaitForSingleObject(parent_handle, INFINITE)` and
//! immediately restores `Shell_TrayWnd` and `Shell_SecondaryTrayWnd` if the
//! main dock exits or crashes unexpectedly.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn parse_parent_pid() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--pid" {
            return args.next()?.parse::<u32>().ok();
        }
    }
    None
}

fn main() {
    let Some(pid) = parse_parent_pid() else {
        return;
    };

    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, FindWindowW, ShowWindow, SW_SHOW,
        };

        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, INFINITE);
            let _ = CloseHandle(handle);
        }

        // Restore primary and all secondary Windows 11 taskbars.
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            let _ = ShowWindow(primary, SW_SHOW);
        }
        let mut cursor = None;
        while let Ok(secondary) =
            FindWindowExW(None, cursor, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            let _ = ShowWindow(secondary, SW_SHOW);
            cursor = Some(secondary);
        }
    }

    #[cfg(not(windows))]
    {
        let _ = pid;
    }
}

