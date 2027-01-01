//! Top-level application window enumeration with `DWMWA_CLOAKED` filtering.

use dock_core::WindowInfo;

/// Enumerates visible, non-cloaked top-level user windows currently open on the desktop.
pub fn enumerate_user_windows() -> Vec<WindowInfo> {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::core::{BOOL, PWSTR};
        use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
        use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
        use windows::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW,
            GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
            IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW,
        };

        struct Collector {
            paths: std::collections::HashMap<u32, String>,
            own_pid: u32,
            foreground: HWND,
            windows: Vec<WindowInfo>,
        }

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let collector = &mut *(lparam.0 as *mut Collector);

            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }

            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == collector.own_pid {
                return BOOL(1);
            }

            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if !eligible(
                ex_style & WS_EX_TOOLWINDOW.0 != 0,
                ex_style & WS_EX_APPWINDOW.0 != 0,
                ex_style & WS_EX_NOACTIVATE.0 != 0,
                GetWindow(hwnd, GW_OWNER).is_ok_and(|owner| !owner.0.is_null()),
            ) {
                return BOOL(1);
            }

            let mut class_buf = [0u16; 128];
            let class_len = GetClassNameW(hwnd, &mut class_buf);
            if class_len > 0 {
                let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
                if matches!(
                    class_name.as_str(),
                    "Progman"
                        | "WorkerW"
                        | "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "TopLevelWindowForOverflowXamlIsland"
                        | "Windows.UI.Core.CoreWindow"
                ) {
                    return BOOL(1);
                }
            }

            // Skip cloaked UWP background / other-virtual-desktop windows.
            let mut cloaked: u32 = 0;
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                std::mem::size_of::<u32>() as u32,
            );
            if cloaked != 0 {
                return BOOL(1);
            }

            let title_len = GetWindowTextLengthW(hwnd);
            // Minimized apps can briefly report an empty title; keep them on the dock.
            if title_len <= 0 && !IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }

            let title = if title_len <= 0 {
                String::new()
            } else {
                let mut title_buf = vec![0u16; (title_len as usize).min(32767) + 1];
                let copied =
                    (GetWindowTextW(hwnd, &mut title_buf).max(0) as usize).min(title_buf.len());
                String::from_utf16_lossy(&title_buf[..copied])
            };

            // Keep elevated/Administrator windows even if OpenProcess returns ACCESS_DENIED.
            let executable_path = collector.paths.entry(pid)
                .or_insert_with(|| query_process_path(pid).unwrap_or_else(|| format!("pid:{pid}")))
                .clone();

            collector.windows.push(WindowInfo {
                hwnd: hwnd.0 as u64,
                process_id: pid,
                title,
                executable_path,
                is_foreground: hwnd == collector.foreground,
                is_minimized: IsIconic(hwnd).as_bool(),
            });

            BOOL(1)
        }

        unsafe fn query_process_path(pid: u32) -> Option<String> {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = vec![0u16; 1024];
            let mut size = buf.len() as u32;
            let res = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            );
            let _ = CloseHandle(handle);
            res.ok()?;
            let len = (size as usize).min(buf.len());
            let path = String::from_utf16_lossy(&buf[..len]);
            if path.is_empty() {
                None
            } else {
                Some(path)
            }
        }

        let mut collector = Collector {
            paths: Default::default(),
            own_pid: std::process::id(),
            foreground: unsafe { GetForegroundWindow() },
            windows: Vec::new(),
        };

        unsafe {
            let _ = EnumWindows(
                Some(enum_proc),
                LPARAM(&mut collector as *mut Collector as isize),
            );
        }

        collector.windows
    }

    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(any(windows, test))]
fn eligible(tool: bool, app: bool, no_activate: bool, owned: bool) -> bool {
    !tool && (app || (!no_activate && !owned))
}

#[test]
fn app_window_overrides_owner_and_noactivate_but_never_toolwindow() {
    assert!(eligible(false, false, false, false));
    assert!(!eligible(false, false, false, true));
    assert!(!eligible(false, false, true, false));
    assert!(eligible(false, true, true, true));
    assert!(!eligible(true, true, false, false));
}
