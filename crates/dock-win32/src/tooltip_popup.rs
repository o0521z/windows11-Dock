//! Click-through floating tooltip for Dock items and widgets.
use crate::{MonitorRect, Win32Error};
#[cfg(windows)]
use std::{cell::RefCell, rc::Rc};
pub struct DockTooltipPopup {
    #[cfg(windows)]
    hwnd: usize,
    #[cfg(windows)]
    state: Rc<RefCell<TooltipState>>,
    visible: bool,
}

impl DockTooltipPopup {
    pub fn new() -> Result<Self, Win32Error> {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::{
                core::{w, PCWSTR},
                Win32::{
                    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
                    Graphics::{Dwm::*, Gdi::*},
                    System::LibraryLoader::GetModuleHandleW,
                    UI::WindowsAndMessaging::*,
                },
            };
            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW DockTooltipPopup: {e}")))?;
            let class_name = w!("Windows11DockDockTooltipPopup");

            unsafe fn docktooltippopup_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<TooltipState>;
                if !ptr.is_null() {
                    if msg == WM_NCDESTROY {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        drop(Rc::from_raw(ptr));
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                    Rc::increment_strong_count(ptr);
                    let state = Rc::from_raw(ptr);

                    match msg {
                        WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
                        WM_CLOSE => return LRESULT(0),
                        WM_ERASEBKGND => return LRESULT(1),
                        WM_PAINT => {
                            let mut ps = PAINTSTRUCT::default();
                            let hdc = BeginPaint(hwnd, &mut ps);
                            let mut rc = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rc);
                            let st = state.borrow().clone();
                            let pw = rc.right.saturating_sub(rc.left);
                            let ph = rc.bottom.saturating_sub(rc.top);
                            if !(1..=1280).contains(&pw)
                                || !(1..=1280).contains(&ph)
                                || hdc.is_invalid()
                            {
                                let _ = EndPaint(hwnd, &ps);
                                return LRESULT(0);
                            }

                            let scale = st.scale.clamp(1.0, 5.0);
                            let sc = |v: i32| ((v as f32) * scale).round() as i32;
                            let mem_dc = CreateCompatibleDC(Some(hdc));
                            if !mem_dc.is_invalid() {
                                let bmi = BITMAPINFO {
                                    bmiHeader: BITMAPINFOHEADER {
                                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                        biWidth: pw,
                                        biHeight: -ph,
                                        biPlanes: 1,
                                        biBitCount: 32,
                                        biCompression: BI_RGB.0,
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                };
                                let mut bits: *mut c_void = std::ptr::null_mut();
                                if let Ok(hbm) = CreateDIBSection(
                                    Some(mem_dc),
                                    &bmi,
                                    DIB_RGB_COLORS,
                                    &mut bits,
                                    None,
                                    0,
                                ) {
                                    if !bits.is_null() {
                                        let old_bm = SelectObject(mem_dc, HGDIOBJ(hbm.0));
                                        std::ptr::write_bytes(
                                            bits.cast::<u8>(),
                                            0,
                                            (pw * ph * 4) as usize,
                                        );
                                        let pixels = std::slice::from_raw_parts_mut(
                                            bits as *mut u8,
                                            (pw as usize) * (ph as usize) * 4,
                                        );
                                        let bg = if st.dark {
                                            [0x26, 0x21, 0x1F, 255]
                                        } else {
                                            [0xfa, 0xf7, 0xf5, 255]
                                        };
                                        for px in pixels.chunks_exact_mut(4) {
                                            px.copy_from_slice(&bg);
                                        }
                                        SetBkMode(mem_dc, TRANSPARENT);
                                        let draw_text = |dc,
                                                         text: &str,
                                                         r: RECT,
                                                         size: i32,
                                                         weight: i32,
                                                         color: COLORREF,
                                                         flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT| {
                                            let f = CreateFontW(
                                                -sc(size).max(10),
                                                0,
                                                0,
                                                0,
                                                weight,
                                                0,
                                                0,
                                                0,
                                                DEFAULT_CHARSET,
                                                OUT_DEFAULT_PRECIS,
                                                Default::default(),
                                                CLEARTYPE_QUALITY,
                                                DEFAULT_PITCH.0 as u32,
                                                w!("Microsoft YaHei UI"),
                                            );
                                            let old_f = SelectObject(dc, HGDIOBJ(f.0));
                                            SetTextColor(dc, color);
                                            let mut mr = r;
                                            let _ = crate::draw_text_safe(dc, text, &mut mr, flags);
                                            let _ = SelectObject(dc, old_f);
                                            let _ = DeleteObject(HGDIOBJ(f.0));
                                        };

                                        let text =
                                            |s: &str,
                                             l: i32,
                                             t: i32,
                                             r: i32,
                                             b: i32,
                                             size,
                                             weight,
                                             color,
                                             align| {
                                                draw_text(
                                                    mem_dc,
                                                    s,
                                                    RECT {
                                                        left: sc(l),
                                                        top: sc(t),
                                                        right: sc(r),
                                                        bottom: sc(b),
                                                    },
                                                    size,
                                                    weight,
                                                    color,
                                                    align
                                                        | DT_VCENTER
                                                        | DT_SINGLELINE
                                                        | DT_NOPREFIX
                                                        | DT_END_ELLIPSIS,
                                                )
                                            };
                                        let fg = if st.dark {
                                            COLORREF(0x00F6F7FA)
                                        } else {
                                            COLORREF(0x001A1D24)
                                        };
                                        if !st.text.is_empty() {
                                            text(
                                                &st.text,
                                                6,
                                                0,
                                                (pw as f32 / scale) as i32 - 6,
                                                26,
                                                12,
                                                500,
                                                fg,
                                                DT_CENTER,
                                            );
                                        }
                                        if st.acrylic
                                            && windows::Win32::Graphics::Gdi::GdiFlush().as_bool()
                                        {
                                            let data = std::slice::from_raw_parts_mut(
                                                bits.cast::<u8>(),
                                                (pw as usize) * (ph as usize) * 4,
                                            );
                                            crate::tray_popup::repair_alpha(data, 192);
                                        }
                                        let _ =
                                            BitBlt(hdc, 0, 0, pw, ph, Some(mem_dc), 0, 0, SRCCOPY);
                                        let _ = SelectObject(mem_dc, old_bm);
                                    }
                                    let _ = DeleteObject(HGDIOBJ(hbm.0));
                                }
                                let _ = DeleteDC(mem_dc);
                            }

                            let _ = EndPaint(hwnd, &ps);
                            return LRESULT(0);
                        }
                        _ => {}
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: guarded_wnd_proc!(docktooltippopup_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT
                    | WS_EX_LAYERED,
                class_name,
                w!("Windows11DockDockTooltipPopup"),
                WS_POPUP,
                0,
                0,
                96,
                26,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW DockTooltipPopup: {e}")))?;

            // A layered transparent window also passes input to other processes.
            if SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).is_err() {
                let _ = DestroyWindow(hwnd);
                return Err(Win32Error::Api("tooltip click-through unavailable".into()));
            }
            let state = Rc::new(RefCell::new(TooltipState::default()));
            let raw = Rc::into_raw(Rc::clone(&state));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != raw as isize {
                drop(Rc::from_raw(raw));
                let _ = DestroyWindow(hwnd);
                return Err(Win32Error::Api(
                    "failed to attach DockTooltipPopup state".into(),
                ));
            }

            let round = DWMWCP_ROUNDSMALL;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const _ as *const c_void,
                std::mem::size_of_val(&round) as u32,
            );
            let backdrop: u32 = 3;
            let supported = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let margins = windows::Win32::UI::Controls::MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let acrylic = supported.is_ok()
                && windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea(hwnd, &margins)
                    .is_ok();
            state.borrow_mut().acrylic = acrylic;
            Ok(Self {
                hwnd: hwnd.0 as usize,
                state,
                visible: false,
            })
        }

        #[cfg(not(windows))]
        {
            Ok(Self { visible: false })
        }
    }
    pub fn is_visible(&self) -> bool {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
            return IsWindowVisible(HWND(self.hwnd as *mut c_void)).as_bool();
        }
        #[cfg(not(windows))]
        {
            self.visible
        }
    }

    pub fn hide(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
            let _ = ShowWindow(HWND(self.hwnd as *mut _), SW_HIDE);
        }
        self.visible = false;
    }
    pub fn show(
        &mut self,
        text: &str,
        anchor_x: i32,
        anchor_y: i32,
        monitor: MonitorRect,
        dark: bool,
    ) {
        if text.trim().is_empty() {
            self.hide();
            return;
        }
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::{
                Foundation::HWND,
                Graphics::{Dwm::*, Gdi::InvalidateRect},
                UI::WindowsAndMessaging::*,
            };

            let logical_w = (text
                .chars()
                .map(|c| if c.is_ascii() { 7.4 } else { 13.4 })
                .sum::<f32>()
                + 24.)
                .clamp(54., 224.);
            let logical_h = 26.;

            let hwnd = HWND(self.hwnd as *mut _);
            let scale = crate::tray_popup::monitor_scale(anchor_x, anchor_y);
            let sc = |v: f32| (v * scale).round() as i32;
            let (left, w) =
                crate::tray_popup::axis(monitor.left, monitor.width, anchor_x, sc(logical_w), true);
            let (top, h) = crate::tray_popup::axis(
                monitor.top,
                monitor.height,
                anchor_y.saturating_sub(sc(8.)),
                sc(logical_h),
                false,
            );
            {
                let mut st = self.state.borrow_mut();
                if self.visible
                    && st.text == text
                    && st.dark == dark
                    && st.rect == (left, top, w, h)
                {
                    return;
                }
                st.rect = (left, top, w, h);
                st.text = text.into();
                st.dark = dark;
                st.scale = scale;
            }

            let dark_val: i32 = if dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
            let border: u32 = if dark { 0x004A4D56 } else { 0x00D0D4DC };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );

            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), left, top, w, h, SWP_NOACTIVATE);
            if !self.visible {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        #[cfg(not(windows))]
        let _ = (anchor_x, anchor_y, monitor, dark);
        self.visible = true;
    }
}

impl Drop for DockTooltipPopup {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow};
            if self.hwnd != 0 {
                let h = HWND(self.hwnd as *mut c_void);

                if IsWindow(Some(h)).as_bool() {
                    let _ = DestroyWindow(h);
                }
            }
        }
    }
}
#[cfg(windows)]
#[derive(Clone, Default)]
struct TooltipState {
    text: String,
    dark: bool,
    acrylic: bool,
    scale: f32,
    rect: (i32, i32, i32, i32),
}
