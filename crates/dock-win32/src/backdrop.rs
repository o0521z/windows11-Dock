//! Official Windows 11 hardware Acrylic Backdrop Blur layer (`DWMWA_SYSTEMBACKDROP_TYPE`).
//!
//! Positioned directly behind the DirectComposition dock host window at the exact
//! floating capsule bounds so magnified icons can float freely above the glass pill
//! while the pill itself blurs the real Windows desktop & windows underneath.

use crate::Win32Error;

/// Hardware-accelerated frosted Acrylic glass window placed right behind the dock pill.
pub struct DockBackdropWindow {
    #[cfg(windows)]
    hwnd: windows::Win32::Foundation::HWND,
    last_bounds: Option<(i32, i32, i32, i32)>,
    last_dark: Option<bool>,
    visible: bool,
}

impl DockBackdropWindow {
    pub fn new() -> Result<Self, Win32Error> {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
            use windows::Win32::Graphics::Dwm::{
                DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW,
                DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_SYSTEMBACKDROP_TYPE,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            };
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::Controls::MARGINS;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, RegisterClassW, CS_HREDRAW, CS_VREDRAW,
                WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
                WS_POPUP,
            };

            unsafe extern "system" fn backdrop_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                use windows::Win32::UI::WindowsAndMessaging::{HTTRANSPARENT, WM_CLOSE, WM_NCHITTEST};
                match msg {
                    WM_CLOSE => LRESULT(0),
                    WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
                    _ => DefWindowProcW(hwnd, msg, wparam, lparam),
                }
            }

            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW: {e}")))?;
            let class_name = w!("Windows11DockAcrylicBackdrop");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(backdrop_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let ex_style =
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
            let hwnd = CreateWindowExW(
                ex_style,
                class_name,
                w!("Windows11 Dock Backdrop"),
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
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW backdrop: {e}")))?;

            // Extend glass frame over the entire client area so DWM draws true Acrylic blur.
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let popup = Self {
                hwnd,
                last_bounds: None,
                last_dark: None,
                visible: false,
            };
            DwmExtendFrameIntoClientArea(hwnd, &margins)
                .map_err(|e| Win32Error::Api(format!("extend frame: {e}")))?;

            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const c_void,
                std::mem::size_of_val(&corner) as u32,
            );

            // Suppress DWM's default 1px border on the backdrop layer so it never double-strokes
            // against Direct2D's glass highlight border.
            let no_border = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &no_border as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );

            let backdrop = DWMSBT_TRANSIENTWINDOW;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const _ as *const c_void,
                std::mem::size_of_val(&backdrop) as u32,
            )
            .map_err(|e| Win32Error::Api(format!("enable Acrylic: {e}")))?;

            Ok(popup)
        }

        #[cfg(not(windows))]
        {
            Ok(Self {
                last_bounds: None,
                last_dark: None,
                visible: false,
            })
        }
    }

    /// Updates the Acrylic backdrop position right behind `dock_raw_hwnd` in screen coordinates.
    pub fn sync(
        &mut self,
        dock_raw_hwnd: usize,
        screen_left: i32,
        screen_top: i32,
        width: i32,
        height: i32,
        dark_mode: bool,
    ) {
        if width <= 4 || height <= 4 || dock_raw_hwnd == 0
            || screen_left.checked_add(width).is_none()
            || screen_top.checked_add(height).is_none()
        {
            self.hide();
            return;
        }

        let bounds = (screen_left, screen_top, width, height);
        let dark_changed = self.last_dark != Some(dark_mode);
        let bounds_changed = self.last_bounds != Some(bounds) || !self.visible;

        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE,
            };
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, SWP_NOACTIVATE, SWP_SHOWWINDOW,
            };

            if dark_changed {
                let dark_val: i32 = if dark_mode { 1 } else { 0 };
                let _ = DwmSetWindowAttribute(
                    self.hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    &dark_val as *const i32 as *const c_void,
                    std::mem::size_of::<i32>() as u32,
                );
            }

            if bounds_changed {
                let insert_after = HWND(dock_raw_hwnd as *mut c_void);
                if SetWindowPos(
                    self.hwnd,
                    Some(insert_after),
                    screen_left,
                    screen_top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                ).is_err() {
                    self.hide();
                    return;
                }
            }
        }

        #[cfg(not(windows))]
        {
            let _ = (dock_raw_hwnd, dark_changed, bounds_changed);
        }

        self.last_dark = Some(dark_mode);
        self.last_bounds = Some(bounds);
        self.visible = true;
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
    }
}

impl Drop for DockBackdropWindow {
    fn drop(&mut self) {
        self.hide();
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow};
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

