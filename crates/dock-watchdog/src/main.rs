//! Ultra-lightweight standalone watchdog process.
//!
//! Spawned by `dock-app` as `dock-watchdog --pid <main_pid> [--restore-pinned]`.
//! Blocks with 0% CPU on `WaitForSingleObject(parent_handle, INFINITE)` and
//! immediately restores `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, and the
//! original non-autohide taskbar state if the main dock exits or crashes unexpectedly.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

struct Args {
    pid: u32,
    restore_pinned: bool,
}

fn parse_args() -> Option<Args> {
    let mut pid = None;
    let mut restore_pinned = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--pid" {
            pid = args.next()?.parse::<u32>().ok();
        } else if arg == "--restore-pinned" {
            restore_pinned = true;
        }
    }
    Some(Args {
        pid: pid?,
        restore_pinned,
    })
}

fn main() {
    let Some(args) = parse_args() else {
        return;
    };

    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{CloseHandle, LPARAM};
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
        };
        use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_SETSTATE, APPBARDATA};
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, FindWindowW, ShowWindow, SW_SHOW,
        };

        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, args.pid) {
            let _ = WaitForSingleObject(handle, INFINITE);
            let _ = CloseHandle(handle);
        }

        // Restore original non-autohide taskbar state first so Explorer reclaims normal work area.
        if let Ok(primary) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) {
            if args.restore_pinned {
                let mut abd = APPBARDATA {
                    cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                    hWnd: primary,
                    lParam: LPARAM(0),
                    ..Default::default()
                };
                let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
            }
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
        let _ = args;
    }
}
