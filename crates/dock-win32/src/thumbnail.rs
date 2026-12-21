//! Zero-copy live window thumbnail preview popup via `DwmRegisterThumbnail`,
//! styled with Windows 11 Acrylic rounded corners and click-to-focus support.

use crate::Win32Error;

/// Manages a lightweight floating preview popup that displays a live DWM thumbnail
/// of a hovered application window without CPU pixel readback.
pub struct DwmThumbnailPreview {
    #[cfg(windows)]
    popup_hwnd: windows::Win32::Foundation::HWND,
    #[cfg(windows)]
    active_thumb: Option<isize>,
    active_source_hwnd: Option<u64>,
}

impl DwmThumbnailPreview {
    pub fn new() -> Result<Self, Win32Error> {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
            use windows::Win32::Graphics::Dwm::{
                DwmExtendFrameIntoClientArea, DWMSBT_TRANSIENTWINDOW,
                DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
                DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            };
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::Controls::MARGINS;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, IsIconic, SetForegroundWindow,
                ShowWindow, GWLP_USERDATA, SW_HIDE, SW_RESTORE, WM_LBUTTONUP,
                RegisterClassW, CS_HREDRAW, CS_VREDRAW,
                WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            };

            unsafe extern "system" fn preview_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                if msg == WM_LBUTTONUP {
                    let src_raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize;
                    if src_raw != 0 {
                        let src = HWND(src_raw as *mut c_void);
                        if IsIconic(src).as_bool() {
                            let _ = ShowWindow(src, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(src);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW: {e}")))?;
            let class_name = w!("Windows11DockPreviewPopup");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(preview_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let popup_hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("Window Preview"),
                WS_POPUP,
                0,
                0,
                260,
                164,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW preview: {e}")))?;

            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(popup_hwnd, &margins);

            let dark_val = 1i32;
            let _ = DwmSetWindowAttribute(
                popup_hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const _ as *const c_void,
                std::mem::size_of_val(&dark_val) as u32,
            );

            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                popup_hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const c_void,
                std::mem::size_of_val(&corner) as u32,
            );

            let backdrop = DWMSBT_TRANSIENTWINDOW;
            let _ = DwmSetWindowAttribute(
                popup_hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const _ as *const c_void,
                std::mem::size_of_val(&backdrop) as u32,
            );

            Ok(Self {
                popup_hwnd,
                active_thumb: None,
                active_source_hwnd: None,
            })
        }

        #[cfg(not(windows))]
        {
            Ok(Self {
                active_source_hwnd: None,
            })
        }
    }

    /// Shows a live DWM thumbnail for `source_hwnd` centered above `(anchor_screen_x, anchor_screen_y)`.
    pub fn show(&mut self, source_hwnd: u64, anchor_screen_x: i32, anchor_screen_y: i32) {
        if self.active_source_hwnd == Some(source_hwnd) {
            return;
        }
        self.hide();

        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::{HWND, RECT};
            use windows::Win32::Graphics::Dwm::{
                DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
                DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
                DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
            };
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowLongPtrW, SetWindowPos, ShowWindow, GWLP_USERDATA, HWND_TOPMOST,
                 SWP_NOACTIVATE, SW_SHOWNOACTIVATE,
            };

            let src = HWND(source_hwnd as *mut c_void);
            let Ok(thumb_id) = DwmRegisterThumbnail(self.popup_hwnd, src) else {
                return;
            };

            let (popup_w, popup_h) = match DwmQueryThumbnailSourceSize(thumb_id) {
                Ok(sz) if sz.cx > 0 && sz.cy > 0 => {
                    let aspect = (sz.cx as f32 / sz.cy as f32).clamp(0.8, 2.2);
                    let w = 256;
                    let h = ((w as f32) / aspect).round() as i32;
                    (w, h.clamp(116, 184))
                }
                _ => (256, 156),
            };

            let left = (anchor_screen_x - popup_w / 2).max(8);
            let top = (anchor_screen_y - popup_h - 22).max(8);
            let _ = SetWindowPos(
                self.popup_hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                popup_w,
                popup_h,
                SWP_NOACTIVATE,
            );

            SetWindowLongPtrW(self.popup_hwnd, GWLP_USERDATA, source_hwnd as isize);

            let pad = 8;
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_OPACITY
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: RECT {
                    left: pad,
                    top: pad,
                    right: popup_w - pad,
                    bottom: popup_h - pad,
                },
                rcSource: RECT::default(),
                opacity: 250,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
            };

            if DwmUpdateThumbnailProperties(thumb_id, &props).is_ok() {
                let _ = ShowWindow(self.popup_hwnd, SW_SHOWNOACTIVATE);
                self.active_thumb = Some(thumb_id);
                self.active_source_hwnd = Some(source_hwnd);
            } else {
                let _ = DwmUnregisterThumbnail(thumb_id);
            }
        }

        #[cfg(not(windows))]
        {
            let _ = (anchor_screen_x, anchor_screen_y);
            self.active_source_hwnd = Some(source_hwnd);
        }
    }

    pub fn hide(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Graphics::Dwm::DwmUnregisterThumbnail;
            use windows::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, ShowWindow, GWLP_USERDATA, SW_HIDE};

            if let Some(id) = self.active_thumb.take() {
                let _ = DwmUnregisterThumbnail(id);
            }
            SetWindowLongPtrW(self.popup_hwnd, GWLP_USERDATA, 0);
            let _ = ShowWindow(self.popup_hwnd, SW_HIDE);
        }
        self.active_source_hwnd = None;
    }
}

impl Drop for DwmThumbnailPreview {
    fn drop(&mut self) {
        self.hide();
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow};
            if IsWindow(Some(self.popup_hwnd)).as_bool() {
                let _ = DestroyWindow(self.popup_hwnd);
            }
        }
    }
}

