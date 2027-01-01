//! Event-driven window change monitor backed by `SetWinEventHook`.
//!
//! Eliminates wasteful background polling by setting an atomic dirty flag whenever
//! windows are created, destroyed, focused, minimized, or renamed.

use std::sync::atomic::{AtomicBool, Ordering};

static WINDOWS_DIRTY: AtomicBool = AtomicBool::new(true);

/// RAII handle holding active Windows event hooks. Unhooks cleanly on `Drop`.
pub struct WinEventWatcher {
    #[cfg(windows)]
    hooks: Vec<windows::Win32::UI::Accessibility::HWINEVENTHOOK>,
}

impl WinEventWatcher {
    /// Installs out-of-context WinEvent hooks on the current UI message-loop thread.
    pub fn install() -> Self {
        WINDOWS_DIRTY.store(true, Ordering::Release);

        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
            use windows::Win32::UI::WindowsAndMessaging::{
                EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE,
                EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
                OBJID_WINDOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
            };

            unsafe extern "system" fn win_event_proc(
                _hook: HWINEVENTHOOK,
                _event: u32,
                _hwnd: HWND,
                id_object: i32,
                id_child: i32,
                _event_thread: u32,
                _event_time: u32,
            ) {
                if id_object == OBJID_WINDOW.0 && id_child == 0 {
                    // Hide a resurrected taskbar before the next composed frame.
                    let _ = crate::taskbar::rehide_native_taskbar();
                    WINDOWS_DIRTY.store(true, Ordering::Release);
                }
            }

            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let ranges = [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
                (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            ];

            let mut hooks = Vec::new();
            for (min_ev, max_ev) in ranges {
                let h = SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags);
                if !h.is_invalid() {
                    hooks.push(h);
                }
            }
            Self { hooks }
        }

        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    /// Returns `true` (and resets the flag) if any desktop window event occurred since last check.
    pub fn take_dirty(&self) -> bool {
        WINDOWS_DIRTY.swap(false, Ordering::AcqRel)
    }
}

impl Drop for WinEventWatcher {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::Accessibility::UnhookWinEvent;
            for h in self.hooks.drain(..) {
                let _ = UnhookWinEvent(h);
            }
        }
    }
}

