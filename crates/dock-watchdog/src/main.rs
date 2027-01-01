//! Ultra-lightweight standalone watchdog process.
//!
//! Spawned by `dock-app` as `dock-watchdog --pid <main_pid> [--restore-pinned]`.
//! Blocks with 0% CPU on `WaitForSingleObject(parent_handle, INFINITE)` and
//! immediately restores `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, and the
//! original non-autohide taskbar state if the main dock exits or crashes unexpectedly.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

struct Args {
    areas: Vec<[i32; 8]>,
    pid: u32,
    restore_pinned: bool,
    restore_min_animate: Option<i32>,
}

fn parse_args() -> Option<Args> {
    let mut areas = Vec::new();
    let mut pid = None;
    let mut restore_pinned = false;
    let mut restore_min_animate = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--pid" {
            pid = args.next()?.parse::<u32>().ok();
        } else if arg == "--work-area" {
            let mut area = [0; 8];
            for coord in &mut area {
                *coord = args.next()?.parse().ok()?;
            }
            areas.push(area);
        } else if arg == "--restore-pinned" {
            restore_pinned = true;
        } else if arg == "--restore-min-animate" {
            restore_min_animate = args.next()?.parse().ok();
        }
    }
    Some(Args {
        areas,
        pid: pid?,
        restore_pinned,
        restore_min_animate,
    })
}

fn main() {
    let Some(args) = parse_args() else {
        return;
    };

    #[cfg(windows)]
    unsafe {
        use dock_win32::taskbar;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
        };
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, args.pid) {
            let _ = WaitForSingleObject(handle, INFINITE);
            let _ = CloseHandle(handle);
        }

        if args.restore_pinned && taskbar::is_native_taskbar_autohide() {
            taskbar::set_native_taskbar_autohide(false);
        }
        if args.restore_min_animate == Some(1) {
            taskbar::set_minimize_animation(true);
        }
        taskbar::set_native_taskbar_visible(true);
        taskbar::restore_work_areas(&args.areas);
    }

    #[cfg(not(windows))]
    {
        let _ = (
            args.pid,
            args.restore_pinned,
            args.restore_min_animate,
            args.areas,
        );
    }
}
