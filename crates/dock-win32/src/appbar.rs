//! Crash-safe desktop work-area reservation via Windows `SHAppBarMessage`.
//!
//! When the dock replaces the native Windows 11 taskbar in visible (non-auto-hide) mode,
//! registering a bottom AppBar reserves exact space so maximized windows stop cleanly
//! above the dock without leaving a blank gap or getting covered by the dock.
//! Windows Explorer automatically reclaims AppBar registrations if the owning process exits.

use crate::{MonitorRect, Win32Error};

/// RAII wrapper around a hidden AppBar registration for bottom work-area reservation.
pub struct AppBarReservation {
    #[cfg(windows)]
    hwnd: windows::Win32::Foundation::HWND,
    registered: bool,
    active_rect: Option<(MonitorRect, i32)>,
}

impl AppBarReservation {
    pub fn new() -> Result<Self, Win32Error> {
        #[cfg(windows)]
        unsafe {
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, RegisterClassW, WNDCLASSW, WS_EX_TOOLWINDOW,
                WS_POPUP,
            };

            unsafe extern "system" fn appbar_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                use windows::Win32::UI::WindowsAndMessaging::{
                    SetWindowLongPtrW, GWLP_USERDATA, WM_CLOSE, WM_USER,
                };
                use std::sync::OnceLock;
                static RESTART: OnceLock<u32> = OnceLock::new();
                let restart = *RESTART.get_or_init(|| unsafe {
                    windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(w!("TaskbarCreated"))
                });
                if restart != 0 && msg == restart {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 2);
                    return LRESULT(0);
                }
                if msg == WM_CLOSE {
                    return LRESULT(0);
                }
                // Defer Shell calls until the message has returned to avoid reentry.
                if msg == WM_USER + 42 && wparam.0 == windows::Win32::UI::Shell::ABN_POSCHANGED as usize {
                    if windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW: {e}")))?;
            let class_name = w!("Windows11DockAppBarHost");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(appbar_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name,
                w!("Windows11 Dock AppBar"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW appbar: {e}")))?;

            Ok(Self {
                hwnd,
                registered: false,
                active_rect: None,
            })
        }

        #[cfg(not(windows))]
        {
            Ok(Self {
                registered: false,
                active_rect: None,
            })
        }
    }

    /// Reserves `height_px` along the bottom edge of `monitor` so maximized windows stay above the dock.
    pub fn reserve_bottom(&mut self, monitor: MonitorRect, height_px: i32) {
        if monitor.width <= 0 || monitor.height <= 1 || height_px <= 0
            || monitor.left.checked_add(monitor.width).is_none()
            || monitor.top.checked_add(monitor.height).is_none()
        {
            self.release();
            return;
        }
        let h = height_px.clamp(24, 160).min(monitor.height - 1);
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                GetWindowLongPtrW, SetWindowLongPtrW, GWLP_USERDATA,
            };
            let dirty = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA);
            if dirty != 0 {
                if dirty == 2 {
                    self.release();
                }
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                self.active_rect = None;
            }
        }
        if self.registered && self.active_rect == Some((monitor, h)) {
            return;
        }

        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::RECT;
            use windows::Win32::UI::Shell::{
                SHAppBarMessage, ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_SETPOS, APPBARDATA,
            };
            use windows::Win32::UI::WindowsAndMessaging::WM_USER;

            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: self.hwnd,
                uCallbackMessage: WM_USER + 42,
                uEdge: ABE_BOTTOM,
                rc: RECT {
                    left: monitor.left,
                    top: monitor.top + monitor.height - h,
                    right: monitor.left + monitor.width,
                    bottom: monitor.top + monitor.height,
                },
                ..Default::default()
            };

            if !self.registered {
                if SHAppBarMessage(ABM_NEW, &mut abd) == 0 {
                    return;
                }
                self.registered = true;
            }

            if SHAppBarMessage(ABM_QUERYPOS, &mut abd) == 0
                || abd.rc.bottom.saturating_sub(monitor.top) <= h
                || abd.rc.right <= abd.rc.left
            {
                self.release();
                return;
            }
            abd.rc.top = abd.rc.bottom - h;
            if SHAppBarMessage(ABM_SETPOS, &mut abd) == 0 {
                self.release();
                return;
            }
        }

        #[cfg(not(windows))]
        {
            self.registered = true;
        }

        self.active_rect = Some((monitor, h));
    }

    /// Releases any active bottom work-area reservation (e.g. when entering auto-hide or exiting).
    pub fn release(&mut self) {
        if !self.registered {
            return;
        }

        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_REMOVE, APPBARDATA};
            let mut abd = APPBARDATA {
                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                hWnd: self.hwnd,
                ..Default::default()
            };
            let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
        }

        self.registered = false;
        self.active_rect = None;
    }
}

impl Drop for AppBarReservation {
    fn drop(&mut self) {
        self.release();
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow};
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(all(test, not(windows)))]
#[test]
fn invalid_monitor_releases_previous_reservation() {
    let mut bar = AppBarReservation::new().unwrap();
    let mut monitor = MonitorRect { left: -800, top: 0, width: 800, height: 20 };
    bar.reserve_bottom(monitor, 100);
    assert_eq!(bar.active_rect, Some((monitor, 19)));
    monitor.left = i32::MAX;
    bar.reserve_bottom(monitor, 100);
    assert!(!bar.registered && bar.active_rect.is_none());
}
