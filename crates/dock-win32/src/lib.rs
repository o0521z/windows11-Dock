//! Thin, isolated `unsafe` boundary for Windows 11 Win32 / COM / DWM APIs.
//!
//! All other crates (`dock-core`, `dock-widgets`) remain 100% Safe Rust.
//! On non-Windows hosts (e.g. macOS/Linux dev machines), lightweight stubs compile cleanly
//! so `cargo test --workspace` always succeeds.

// The ABI boundary itself cannot unwind. Log via the panic hook, then let
// the outer message loop shut down and restore the taskbar on the UI thread.
#[cfg(windows)]
macro_rules! guarded_wnd_proc {
    ($handler:ident) => {{
        unsafe extern "system" fn dispatch(
            hwnd: windows::Win32::Foundation::HWND,
            msg: u32,
            wp: windows::Win32::Foundation::WPARAM,
            lp: windows::Win32::Foundation::LPARAM,
        ) -> windows::Win32::Foundation::LRESULT {
            match std::panic::catch_unwind(|| $handler(hwnd, msg, wp, lp)) {
                Ok(result) => result,
                Err(_) => {
                    windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(1);
                    windows::Win32::Foundation::LRESULT(0)
                }
            }
        }
        Some(dispatch)
    }};
}

pub mod appbar;
pub mod backdrop;
pub mod clock_popup;
pub mod events;
pub mod fullscreen;
pub mod icons;
pub mod ime_popup;
pub mod launcher;
pub mod media;
pub mod menu;
pub mod sysinfo;
pub mod systray;
pub mod taskbar;
pub mod thumbnail;
pub mod tooltip_popup;
pub mod tracker;
pub mod tray_popup;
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

/// Prepares a non-empty, NUL-terminated UTF-16 buffer for Win32 `DrawTextW`.
///
/// Returns `None` for empty or all-NUL strings so callers never pass an empty Rust
/// `Vec<u16>` dangling pointer (`NonNull::<u16>::dangling() == 0x2`) into `user32!DrawTextW`,
/// which otherwise crashes with `0xC0000005` reading `[0x2]` (notably under `DT_END_ELLIPSIS`).
#[cfg(any(windows, test))]
pub(crate) fn prepare_draw_text_utf16(text: &str) -> Option<(Vec<u16>, usize)> {
    let mut buf: Vec<u16> = text
        .encode_utf16()
        .filter(|&u| u != 0)
        .take(i32::MAX as usize)
        .collect();
    // Reject oversized input rather than splitting a UTF-16 surrogate pair.
    if buf.is_empty() || buf.len() >= i32::MAX as usize {
        return None;
    }
    let len = buf.len();
    buf.push(0);
    Some((buf, len))
}

/// Safely invokes Win32 `DrawTextW`, guarding against invalid HDCs, inverted/empty rectangles,
/// empty strings (dangling `0x2` UTF-16 pointer), and embedded NULs.
#[cfg(windows)]
pub(crate) unsafe fn draw_text_safe(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    text: &str,
    rect: &mut windows::Win32::Foundation::RECT,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) -> i32 {
    // DT_MODIFYSTRING may append four characters beyond the counted slice.
    // This drawing-only API never accepts a writable output request.
    if flags.contains(windows::Win32::Graphics::Gdi::DT_MODIFYSTRING) {
        return 0;
    }
    if hdc.is_invalid() || rect.right <= rect.left || rect.bottom <= rect.top {
        return 0;
    }
    let Some((mut buf, len)) = prepare_draw_text_utf16(text) else {
        return 0;
    };
    windows::Win32::Graphics::Gdi::DrawTextW(hdc, &mut buf[..len], rect, flags)
}

#[cfg(test)]
mod draw_text_tests {
    use super::prepare_draw_text_utf16;

    #[test]
    fn empty_and_nul_only_strings_never_produce_dangling_drawtext_slice() {
        assert_eq!(prepare_draw_text_utf16(""), None);
        assert_eq!(prepare_draw_text_utf16("\0\0"), None);

        let (buf, len) = prepare_draw_text_utf16("聚焦\0搜索").expect("non-empty text");
        assert_eq!(len, 4);
        assert_eq!(buf.len(), 5);
        assert_eq!(buf[len], 0);
        assert_ne!(buf.as_ptr() as usize, 2);
    }

    #[test]
    fn counts_surrogate_pairs_and_excludes_the_terminator() {
        let (buf, len) = prepare_draw_text_utf16("\0🔍\0中\0").unwrap();
        assert_eq!(len, 3);
        assert_eq!(String::from_utf16(&buf[..len]).unwrap(), "🔍中");
        assert_eq!(&buf[len..], &[0]);
    }

    #[cfg(windows)]
    #[test]
    fn draw_text_handles_startup_tooltip_and_rejects_writeback() {
        use super::draw_text_safe;
        use windows::Win32::{Foundation::RECT, Graphics::Gdi::*};
        let flags = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
        assert_eq!(flags.0, 0x8825);
        let mut rect = RECT {
            left: 6,
            top: 0,
            right: 90,
            bottom: 26,
        };
        unsafe {
            assert_eq!(draw_text_safe(HDC::default(), "Dock", &mut rect, flags), 0);
            let dc = CreateCompatibleDC(None);
            assert!(!dc.is_invalid());
            for text in ["", "\0", "\0\0"] {
                assert_eq!(draw_text_safe(dc, text, &mut rect, flags), 0);
            }
            assert_eq!(
                draw_text_safe(dc, "Dock", &mut rect, flags | DT_MODIFYSTRING),
                0
            );
            assert!(draw_text_safe(dc, "Do\0ck", &mut rect, flags | DT_CALCRECT) > 0);
            rect.bottom = rect.top;
            assert_eq!(draw_text_safe(dc, "Dock", &mut rect, flags), 0);
            let _ = DeleteDC(dc);
        }
    }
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

#[cfg(windows)]
static CRASH_LOG: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

#[cfg(windows)]
pub fn log_render_failure(error: &dyn std::fmt::Display) {
    use std::io::Write;
    if let Some(mut file) = CRASH_LOG.get() {
        let _ = writeln!(file, "[GPU] version={} {error}", env!("CARGO_PKG_VERSION"));
    }
}

/// Installs a Windows unhandled SEH exception filter that records the exact exception code and
/// faulting address into `log_path` before termination.
pub fn install_crash_handler(log_path: std::path::PathBuf) {
    #[cfg(not(windows))]
    let _ = log_path;

    #[cfg(windows)]
    unsafe {
        use std::io::Write;
        use windows::Win32::System::Diagnostics::Debug::{
            SetUnhandledExceptionFilter, EXCEPTION_POINTERS,
        };

        // Avoid allocating paths and opening files on a faulting thread.
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
        else {
            return;
        };
        let _ = CRASH_LOG.set(file);

        unsafe extern "system" fn seh_filter(info: *const EXCEPTION_POINTERS) -> i32 {
            const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
            if let Some(mut f) = CRASH_LOG.get() {
                let (code, addr) = if !info.is_null() && !(*info).ExceptionRecord.is_null() {
                    let rec = &*(*info).ExceptionRecord;
                    (rec.ExceptionCode.0 as u32, rec.ExceptionAddress as usize)
                } else {
                    (0, 0)
                };
                let _ = writeln!(
                    f,
                    "[SEH] version={} exception=0x{:08X} addr=0x{:016X}",
                    env!("CARGO_PKG_VERSION"),
                    code,
                    addr
                );
            }
            EXCEPTION_CONTINUE_SEARCH
        }

        let _ = SetUnhandledExceptionFilter(Some(seh_filter));
    }
}

#[cfg(windows)]
fn is_process_foreground(target_hwnd: windows::Win32::Foundation::HWND, target_pid: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let fg = GetForegroundWindow();
        // Explorer, UWP hosts and browsers can own unrelated top-level windows.
        let root = GetAncestor(target_hwnd, GA_ROOTOWNER);
        window_matches_process(fg.0 as u64, target_pid)
            && IsWindowVisible(fg).as_bool()
            && !IsIconic(fg).as_bool()
            && (fg == target_hwnd || (!root.0.is_null() && GetAncestor(fg, GA_ROOTOWNER) == root))
    }
}

/// Reliably restores and activates a top-level application window even when called from
/// a `WS_EX_NOACTIVATE` Dock window subject to Windows Foreground Lock.
#[cfg(windows)]
fn activate_window_reliably(hwnd: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        IsWindowEnabled, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetLastActivePopup,
        GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
        SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow, SW_RESTORE,
    };

    unsafe {
        if hwnd.0.is_null() || !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }

        let mut target_pid = 0u32;
        if GetWindowThreadProcessId(hwnd, Some(&mut target_pid)) == 0
            || target_pid == 0
            || !IsWindowVisible(hwnd).as_bool()
            || IsHungAppWindow(hwnd).as_bool()
        {
            return false;
        }
        let _ = AllowSetForegroundWindow(target_pid);
        let restore = |h| {
            if IsIconic(h).as_bool() {
                let _ = ShowWindowAsync(h, SW_RESTORE);
            }
        };
        restore(hwnd);
        let popup = GetLastActivePopup(hwnd);
        let target = if popup != hwnd
            && window_matches_process(popup.0 as u64, target_pid)
            && IsWindowVisible(popup).as_bool()
            && IsWindowEnabled(popup).as_bool()
            && !IsHungAppWindow(popup).as_bool()
        {
            restore(popup);
            popup
        } else {
            hwnd
        };
        let mut pid = 0;
        let target_tid = GetWindowThreadProcessId(target, Some(&mut pid));
        if target_tid == 0 || pid != target_pid || !IsWindowEnabled(target).as_bool() {
            return false;
        }

        // 1. Direct activation (fast path).
        let _ = SetForegroundWindow(target);
        if is_process_foreground(target, target_pid) {
            return true;
        }

        // 2. Bridge input queues immediately. `SwitchToThisWindow` can wake the hidden
        //    native taskbar, so it is reserved for the last-resort path below.
        let cur_tid = GetCurrentThreadId();
        let fg = GetForegroundWindow();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        struct Attachment(u32, u32);
        impl Drop for Attachment {
            fn drop(&mut self) {
                unsafe {
                    let _ = AttachThreadInput(self.0, self.1, false);
                }
            }
        }
        let attach = |tid| {
            (tid != 0 && tid != cur_tid && AttachThreadInput(cur_tid, tid, true).as_bool())
                .then(|| Attachment(cur_tid, tid))
        };
        if !window_matches_process(target.0 as u64, target_pid) || IsHungAppWindow(target).as_bool()
        {
            return false;
        }
        {
            let _foreground =
                (!fg.0.is_null() && !IsHungAppWindow(fg).as_bool()).then(|| attach(fg_tid));
            let _target = (target_tid != fg_tid).then(|| attach(target_tid));
            let _ = BringWindowToTop(target);
            let _ = SetForegroundWindow(target);
        }
        if is_process_foreground(target, target_pid) {
            return true;
        }

        // 4. Last resort only. Synthetic input is observable and subject to UIPI.
        if !window_matches_process(target.0 as u64, target_pid)
            || !IsWindowVisible(target).as_bool()
            || GetForegroundWindow() != fg
        {
            return is_process_foreground(target, target_pid);
        }
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0xFF),
                        ..Default::default()
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0xFF),
                        dwFlags: KEYEVENTF_KEYUP,
                        ..Default::default()
                    },
                },
            },
        ];
        let size = std::mem::size_of::<INPUT>() as i32;
        let sent = SendInput(&inputs, size);
        if sent == 1 {
            let _ = SendInput(&inputs[1..], size);
        }
        if sent != 2 || !window_matches_process(target.0 as u64, target_pid) {
            return is_process_foreground(target, target_pid);
        }
        let _ = BringWindowToTop(target);
        let _ = SetForegroundWindow(target);
        if !is_process_foreground(target, target_pid) {
            SwitchToThisWindow(target, true);
        }
        is_process_foreground(target, target_pid)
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
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        if let Some(raw) = existing_hwnd {
            let hwnd = HWND(raw as *mut std::ffi::c_void);
            if activate_window_reliably(hwnd) {
                return Ok(());
            }
            return Err(Win32Error::Api("foreground activation denied".into()));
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
            let result = ShellExecuteW(
                None,
                PCWSTR(open.as_ptr()),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if result.0 as isize <= 32 {
                return Err(Win32Error::Api(format!(
                    "ShellExecuteW failed: {}",
                    result.0 as isize
                )));
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = (executable, existing_hwnd);
        Err(Win32Error::UnsupportedPlatform)
    }
}

#[cfg(windows)]
pub fn window_matches_process(raw: u64, expected_pid: u32) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(HWND(raw as *mut _), Some(&mut pid));
    }
    pid != 0 && pid == expected_pid
}

#[cfg(any(windows, test))]
fn click_target(
    windows: &[(u64, u32, bool)],
    foreground: u64,
    foreground_pid: u32,
) -> Option<(u64, bool)> {
    if foreground != 0 {
        if let Some(&(hwnd, _, minimized)) = windows.iter().find(|w| w.0 == foreground) {
            if !minimized {
                return Some((hwnd, true));
            }
        } else if foreground_pid != 0
            && windows
                .iter()
                .any(|&(_, pid, minimized)| pid == foreground_pid && !minimized)
        {
            // Dialogs/popups owned by the same process should minimize with the app.
            return Some((foreground, true));
        }
    }
    windows
        .iter()
        .find(|(_, _, minimized)| !minimized)
        .or_else(|| windows.first())
        .map(|&(hwnd, _, _)| (hwnd, false))
}

#[test]
fn foreground_wins_over_first_window_and_minimized_windows_restore() {
    let windows = [(1, 10, true), (2, 20, false), (3, 30, false)];
    assert_eq!(click_target(&windows, 3, 30), Some((3, true)));
    assert_eq!(click_target(&windows, 99, 30), Some((99, true)));
    assert_eq!(click_target(&windows, 0, 0), Some((2, false)));
    assert_eq!(click_target(&windows[..1], 1, 10), Some((1, false)));
    assert_eq!(click_target(&[], 0, 0), None);
}

/// Dock icon click behavior:
/// - If any window of this app is currently the active foreground window (including maximized/fullscreen),
///   clicking its Dock icon minimizes it cleanly (`SW_MINIMIZE`).
/// - Otherwise restores (if minimized) and activates its window reliably.
/// - If no window is open, launches `executable`.
pub fn toggle_or_launch_app(executable: &str, window_hwnds: &[u64]) -> Result<(), Win32Error> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
            ShowWindowAsync, SW_MINIMIZE,
        };

        if window_hwnds.is_empty() {
            if executable.is_empty() || executable.starts_with("pid:") {
                return Err(Win32Error::Api("no launchable path".into()));
            }
            return launch_or_activate(executable, None);
        }

        unsafe {
            let windows: Vec<_> = window_hwnds
                .iter()
                .copied()
                .filter_map(|raw| {
                    let h = HWND(raw as *mut _);
                    if raw == 0 || !IsWindowVisible(h).as_bool() {
                        return None;
                    }
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, Some(&mut pid));
                    Some((raw, pid, IsIconic(h).as_bool()))
                })
                .collect();
            let foreground = GetForegroundWindow();
            let mut foreground_pid = 0u32;
            if !foreground.0.is_null() {
                GetWindowThreadProcessId(foreground, Some(&mut foreground_pid));
            }
            let (raw, minimize) = click_target(&windows, foreground.0 as u64, foreground_pid)
                .ok_or_else(|| Win32Error::Api("application window closed".into()))?;
            let hwnd = HWND(raw as *mut _);
            if minimize {
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            } else if !activate_window_reliably(hwnd) {
                return Err(Win32Error::Api("foreground activation denied".into()));
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = (executable, window_hwnds);
        Err(Win32Error::UnsupportedPlatform)
    }
}
