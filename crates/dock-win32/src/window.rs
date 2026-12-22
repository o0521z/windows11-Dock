//! Borderless, topmost, non-activating, DirectComposition-ready dock host window
//! with interactive mouse hover tracking, left/right-click dispatch, mouse wheel,
//! drag-and-drop pinning (`WM_DROPFILES`), global toggle hotkey (`Ctrl+Alt+B`),
//! and `WM_NCHITTEST` click-through outside the floating dock capsule.

use crate::{MonitorRect, Win32Error};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

/// High-level UI events emitted by the native Win32 window procedure.
#[derive(Debug, Clone, PartialEq)]
pub enum WindowUiEvent {
    PointerMoved {
        x: f32,
        y: f32,
    },
    PointerLeft,
    LeftDown {
        x: f32,
        y: f32,
    },
    LeftUp {
        x: f32,
        y: f32,
    },
    MiddleClick {
        x: f32,
        y: f32,
    },
    MouseWheel {
        x: f32,
        y: f32,
        delta: i32,
    },
    RightClick {
        x: f32,
        y: f32,
        screen_x: i32,
        screen_y: i32,
    },
    FilesDropped(Vec<String>),
    ToggleDockHotkey,
    QuickSearchHotkey,
    Closed,
}

/// Client-space rectangle that captures pointer events; clicks outside pass through
/// to underlying Windows desktop/application windows (`HTTRANSPARENT`).
#[derive(Debug, Clone, Copy, Default)]
pub struct HitBounds {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl HitBounds {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

fn compact_rect(
    m: MonitorRect,
    width: i32,
    height: i32,
    bottom_offset: i32,
) -> Option<(i32, i32, i32, i32)> {
    if m.width <= 0 || m.height <= 0 {
        return None;
    }
    let w = width.max(120).min(m.width);
    let h = height.max(16).min(m.height);
    m.left.checked_add(m.width)?;
    let x = m.left.checked_add((m.width - w) / 2)?;
    let y = m
        .top
        .checked_add(m.height)?
        .checked_sub(h)?
        .checked_sub(bottom_offset.clamp(0, m.height - h))?;
    Some((x, y, w, h))
}

#[test]
fn compact_rect_centers_and_clamps() {
    let m = MonitorRect {
        left: -1920,
        top: -1080,
        width: 1920,
        height: 1080,
    };
    assert_eq!(compact_rect(m, 450, 64, 8), Some((-1185, -72, 450, 64)));
    assert_eq!(compact_rect(m, 168, 24, 0), Some((-1044, -24, 168, 24)));
    assert_eq!(
        compact_rect(
            MonitorRect {
                width: 90,
                height: 30,
                ..m
            },
            196,
            56,
            0
        ),
        Some((-1920, -1080, 90, 30))
    );
    assert_eq!(
        compact_rect(MonitorRect { top: i32::MAX, ..m }, 196, 56, 0),
        None
    );
}

/// Handle to the native dock host window and its safe event stream.
pub struct DockWindowHandle {
    pub raw_hwnd: usize,
    pub origin_x: i32,
    pub origin_y: i32,
    pub width: i32,
    pub height: i32,
    bottom_offset: i32,
    monitor: MonitorRect,
    hit_bounds: Arc<Mutex<HitBounds>>,
    events: Receiver<WindowUiEvent>,
}

impl DockWindowHandle {
    pub fn set_hit_bounds(&self, bounds: HitBounds) {
        if let Ok(mut guard) = self.hit_bounds.lock() {
            *guard = bounds;
        }
    }

    pub fn client_to_screen(&self, x: f32, y: f32) -> (i32, i32) {
        (
            self.origin_x.saturating_add(x.round() as i32),
            self.origin_y.saturating_add(y.round() as i32),
        )
    }

    pub fn monitor_bottom_y(&self) -> i32 {
        self.monitor.top.saturating_add(self.monitor.height)
    }

    pub fn current_monitor_rect(&self) -> MonitorRect {
        self.monitor
    }

    /// Tightly fits the dock host window around `(desired_width, desired_height)` centered at the
    /// bottom of the active monitor so screenshot tools (e.g. PixPin) never see a full-screen-wide
    /// invisible window box across the bottom of the desktop.
    pub fn sync_compact_bounds(
        &mut self,
        desired_width: i32,
        desired_height: i32,
        bottom_offset: i32,
    ) -> bool {
        let Some((new_x, new_y, new_w, new_h)) =
            compact_rect(self.monitor, desired_width, desired_height, bottom_offset)
        else {
            return false;
        };
        if new_x == self.origin_x
            && new_y == self.origin_y
            && new_w == self.width
            && new_h == self.height
            && bottom_offset == self.bottom_offset
        {
            return false;
        }

        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE,
            };
            let hwnd = HWND(self.raw_hwnd as *mut c_void);
            if SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                new_x,
                new_y,
                new_w,
                new_h,
                SWP_NOACTIVATE,
            )
            .is_err()
            {
                return false;
            }
        }

        self.origin_x = new_x;
        self.origin_y = new_y;
        self.width = new_w;
        self.height = new_h;
        self.bottom_offset = bottom_offset;
        true
    }

    /// Repositions and resizes the dock host window onto another monitor (`FollowCursor` mode).
    pub fn move_to_monitor(&mut self, monitor: MonitorRect) -> bool {
        if monitor.width <= 0 || monitor.height <= 0 {
            return false;
        }
        if monitor == self.monitor {
            return false;
        }
        let Some((new_x, new_y, new_w, new_h)) =
            compact_rect(monitor, self.width, self.height, self.bottom_offset)
        else {
            return false;
        };

        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE,
            };
            let hwnd = HWND(self.raw_hwnd as *mut c_void);
            if SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                new_x,
                new_y,
                new_w,
                new_h,
                SWP_NOACTIVATE,
            )
            .is_err()
            {
                return false;
            }
        }

        self.origin_x = new_x;
        self.origin_y = new_y;
        self.width = new_w;
        self.height = new_h;
        self.monitor = monitor;
        true
    }

    pub fn poll_events(&self) -> Vec<WindowUiEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.events.try_recv() {
            out.push(ev);
        }
        out
    }
}

impl Drop for DockWindowHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow};
            if self.raw_hwnd != 0 {
                let hwnd = HWND(self.raw_hwnd as *mut c_void);
                if IsWindow(Some(hwnd)).as_bool() {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }
}

/// Returns the primary monitor bounds in physical pixels.
pub fn primary_monitor_rect() -> MonitorRect {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
        };

        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let rc = info.rcMonitor;
            return MonitorRect {
                left: rc.left,
                top: rc.top,
                width: rc.right - rc.left,
                height: rc.bottom - rc.top,
            };
        }
        MonitorRect {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        }
    }

    #[cfg(not(windows))]
    {
        MonitorRect {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        }
    }
}

/// Creates a transparent, topmost, non-activating Win32 window sized along the bottom edge
/// with headroom for macOS-style icon magnification.
pub fn create_dock_window(surface_height: i32) -> Result<DockWindowHandle, Win32Error> {
    let (tx, rx) = mpsc::channel();
    let hit_bounds = Arc::new(Mutex::new(HitBounds::default()));
    let monitor = primary_monitor_rect();
    let (origin_x, origin_y, width, surface_height) = compact_rect(monitor, 450, surface_height, 0)
        .ok_or_else(|| Win32Error::Api("invalid primary monitor bounds".into()))?;

    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use std::sync::mpsc::Sender;
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
        use windows::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        };
        use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::Controls::WM_MOUSELEAVE;
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            RegisterHotKey, TrackMouseEvent, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
            TME_LEAVE, TRACKMOUSEEVENT, VK_SPACE,
        };
        use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, PostQuitMessage, RegisterClassW,
            SetWindowLongPtrW, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTCLIENT,
            HTTRANSPARENT, SW_SHOWNOACTIVATE, WM_DESTROY, WM_DROPFILES, WM_HOTKEY, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_RBUTTONUP,
            WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_POPUP,
        };

        const HOTKEY_TOGGLE_DOCK: i32 = 1;
        const HOTKEY_QUICK_SEARCH: i32 = 2;

        struct WindowUserState {
            tx: Sender<WindowUiEvent>,
            hit_bounds: Arc<Mutex<HitBounds>>,
            tracking_leave: std::cell::Cell<bool>,
        }

        fn unpack_xy(lparam: LPARAM) -> (f32, f32) {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            (x, y)
        }

        unsafe fn wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowUserState;
            if !ptr.is_null() {
                // Retain this dispatch across nested messages, including destruction.
                std::rc::Rc::increment_strong_count(ptr);
                let state = std::rc::Rc::from_raw(ptr);
                match msg {
                    WM_NCHITTEST => {
                        let (sx, sy) = unpack_xy(lparam);
                        let mut pt = POINT {
                            x: sx as i32,
                            y: sy as i32,
                        };
                        let _ = ScreenToClient(hwnd, &mut pt);
                        let inside = state
                            .hit_bounds
                            .lock()
                            .map(|b| b.contains(pt.x as f32, pt.y as f32))
                            .unwrap_or(false);
                        return if inside {
                            LRESULT(HTCLIENT as isize)
                        } else {
                            LRESULT(HTTRANSPARENT as isize)
                        };
                    }
                    WM_MOUSEMOVE => {
                        if !state.tracking_leave.get() {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            if TrackMouseEvent(&mut tme).is_ok() {
                                state.tracking_leave.set(true);
                            }
                        }
                        let (x, y) = unpack_xy(lparam);
                        let _ = state.tx.send(WindowUiEvent::PointerMoved { x, y });
                        return LRESULT(0);
                    }
                    WM_MOUSELEAVE => {
                        state.tracking_leave.set(false);
                        let _ = state.tx.send(WindowUiEvent::PointerLeft);
                        return LRESULT(0);
                    }
                    WM_LBUTTONDOWN => {
                        let (x, y) = unpack_xy(lparam);
                        let _ = state.tx.send(WindowUiEvent::LeftDown { x, y });
                        return LRESULT(0);
                    }
                    WM_LBUTTONUP => {
                        let (x, y) = unpack_xy(lparam);
                        let _ = state.tx.send(WindowUiEvent::LeftUp { x, y });
                        return LRESULT(0);
                    }
                    WM_MBUTTONUP => {
                        let (x, y) = unpack_xy(lparam);
                        let _ = state.tx.send(WindowUiEvent::MiddleClick { x, y });
                        return LRESULT(0);
                    }
                    WM_MOUSEWHEEL => {
                        let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                        let (sx, sy) = unpack_xy(lparam);
                        let mut pt = POINT {
                            x: sx as i32,
                            y: sy as i32,
                        };
                        let _ = ScreenToClient(hwnd, &mut pt);
                        let _ = state.tx.send(WindowUiEvent::MouseWheel {
                            x: pt.x as f32,
                            y: pt.y as f32,
                            delta,
                        });
                        return LRESULT(0);
                    }
                    WM_RBUTTONUP => {
                        let (x, y) = unpack_xy(lparam);
                        let mut pt = POINT {
                            x: x as i32,
                            y: y as i32,
                        };
                        let _ = ClientToScreen(hwnd, &mut pt);
                        let _ = state.tx.send(WindowUiEvent::RightClick {
                            x,
                            y,
                            screen_x: pt.x,
                            screen_y: pt.y,
                        });
                        return LRESULT(0);
                    }
                    WM_DROPFILES => {
                        let hdrop = HDROP(wparam.0 as *mut c_void);
                        let count = DragQueryFileW(hdrop, u32::MAX, None);
                        let mut files = Vec::new();
                        for idx in 0..count {
                            let len = DragQueryFileW(hdrop, idx, None);
                            if (1..=32_767).contains(&len) {
                                let mut buf = vec![0u16; (len + 1) as usize];
                                let copied = DragQueryFileW(hdrop, idx, Some(&mut buf));
                                if copied == len {
                                    if let Ok(path) = String::from_utf16(&buf[..copied as usize]) {
                                        files.push(path);
                                    }
                                }
                            }
                        }
                        DragFinish(hdrop);
                        if !files.is_empty() {
                            let _ = state.tx.send(WindowUiEvent::FilesDropped(files));
                        }
                        return LRESULT(0);
                    }
                    WM_HOTKEY => {
                        match wparam.0 as i32 {
                            HOTKEY_TOGGLE_DOCK => {
                                let _ = state.tx.send(WindowUiEvent::ToggleDockHotkey);
                            }
                            HOTKEY_QUICK_SEARCH => {
                                let _ = state.tx.send(WindowUiEvent::QuickSearchHotkey);
                            }
                            _ => {}
                        }
                        return LRESULT(0);
                    }
                    WM_DESTROY => {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_TOGGLE_DOCK);
                        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_QUICK_SEARCH);
                        let _ = state.tx.send(WindowUiEvent::Closed);
                        drop(std::rc::Rc::from_raw(ptr));
                        PostQuitMessage(0);
                        return LRESULT(0);
                    }
                    _ => {}
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        let module = GetModuleHandleW(PCWSTR::null())
            .map_err(|e| Win32Error::Api(format!("GetModuleHandleW: {e}")))?;
        let class_name = w!("Windows11DockHostWindow");

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: guarded_wnd_proc!(wnd_proc),
            hInstance: HINSTANCE(module.0),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let ex_style =
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;

        let hwnd = CreateWindowExW(
            ex_style,
            class_name,
            w!("Windows11 Dock"),
            WS_POPUP,
            origin_x,
            origin_y,
            width,
            surface_height,
            None,
            None,
            Some(HINSTANCE(module.0)),
            None,
        )
        .map_err(|e| Win32Error::Api(format!("CreateWindowExW: {e}")))?;

        let user_state = std::rc::Rc::new(WindowUserState {
            tx,
            hit_bounds: Arc::clone(&hit_bounds),
            tracking_leave: Default::default(),
        });
        let ptr = std::rc::Rc::into_raw(user_state);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != ptr as isize {
            drop(std::rc::Rc::from_raw(ptr));
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
            return Err(Win32Error::Api("failed to attach dock window state".into()));
        }

        // Accept dragging `.exe`/`.lnk` shortcuts onto the dock to pin them.
        DragAcceptFiles(hwnd, true);
        // Global Ctrl+Alt+B shortcut to show/hide the dock and Alt+Space for Quick Search.
        if let Err(err) = RegisterHotKey(
            Some(hwnd),
            HOTKEY_TOGGLE_DOCK,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            b'B' as u32,
        ) {
            tracing::warn!(%err, "global hotkey unavailable");
        }
        if let Err(err) = RegisterHotKey(
            Some(hwnd),
            HOTKEY_QUICK_SEARCH,
            MOD_ALT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        ) {
            tracing::warn!(%err, "global hotkey unavailable");
        }

        // Keep the compact transparent host surface strictly borderless (no 1px DWM top line).
        // Rounded corners and frosted Acrylic blur belong exclusively to DockBackdropWindow + Direct2D.
        let corner_pref = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const _ as *const c_void,
            std::mem::size_of_val(&corner_pref) as u32,
        );
        let no_border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &no_border as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );

        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        Ok(DockWindowHandle {
            raw_hwnd: hwnd.0 as usize,
            origin_x,
            origin_y,
            width,
            height: surface_height,
            bottom_offset: 0,
            monitor,
            hit_bounds,
            events: rx,
        })
    }

    #[cfg(not(windows))]
    {
        let _ = tx;
        Ok(DockWindowHandle {
            raw_hwnd: 0,
            origin_x,
            origin_y,
            width,
            height: surface_height,
            bottom_offset: 0,
            monitor,
            hit_bounds,
            events: rx,
        })
    }
}
