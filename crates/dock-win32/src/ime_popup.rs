//! Native Acrylic keyboard layout picker.
use crate::{MonitorRect, Win32Error};
#[cfg(windows)]
use std::{cell::RefCell, rc::Rc};
pub struct ImeSwitcherPopup {
    #[cfg(windows)]
    hwnd: usize,
    #[cfg(windows)]
    state: Rc<RefCell<ImePopupState>>,
    visible: bool,
}

impl ImeSwitcherPopup {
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
                    UI::{
                        Controls::WM_MOUSELEAVE, Input::KeyboardAndMouse::*, WindowsAndMessaging::*,
                    },
                },
            };
            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW ImeSwitcherPopup: {e}")))?;
            let class_name = w!("Windows11DockImeSwitcherPopup");

            unsafe extern "system" fn imeswitcherpopup_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<ImePopupState>;
                if !ptr.is_null() {
                    if msg == WM_NCDESTROY {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        drop(Rc::from_raw(ptr));
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                    Rc::increment_strong_count(ptr);
                    let state = Rc::from_raw(ptr);

                    let x = lparam.0 as i16 as i32;
                    let y = (lparam.0 >> 16) as i16 as i32;
                    match msg {
                        WM_ERASEBKGND => return LRESULT(1),
                        WM_MOUSEWHEEL => {
                            let mut st = state.borrow_mut();
                            st.offset = if (wparam.0 >> 16) as i16 > 0 {
                                st.offset.saturating_sub(1)
                            } else {
                                (st.offset + 1).min(st.layouts.len().saturating_sub(st.capacity))
                            };
                            st.hovered = None;
                            drop(st);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            return LRESULT(0);
                        }
                        WM_MOUSEMOVE => {
                            let (nt, changed) = {
                                let mut st = state.borrow_mut();
                                let nt = !st.tracking_leave;
                                st.tracking_leave = true;
                                let hit = st.hit_row(x, y);
                                let ch = hit != st.hovered;
                                st.hovered = hit;
                                (nt, ch)
                            };
                            if nt {
                                let mut tme = TRACKMOUSEEVENT {
                                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                    dwFlags: TME_LEAVE,
                                    hwndTrack: hwnd,
                                    dwHoverTime: 0,
                                };
                                let _ = TrackMouseEvent(&mut tme);
                            }
                            if changed {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                            return LRESULT(0);
                        }
                        WM_MOUSELEAVE => {
                            let mut st = state.borrow_mut();
                            st.tracking_leave = false;
                            st.hovered = None;
                            drop(st);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            return LRESULT(0);
                        }

                        WM_CLOSE | WM_ACTIVATE | WM_KEYDOWN
                            if msg == WM_CLOSE
                                || msg == WM_ACTIVATE
                                    && (wparam.0 & 65535) as u32 == WA_INACTIVE
                                || msg == WM_KEYDOWN && wparam.0 as u16 == VK_ESCAPE.0 =>
                        {
                            state.borrow_mut().hovered = None;
                            let _ = ShowWindow(hwnd, SW_HIDE);
                            return LRESULT(0);
                        }
                        WM_LBUTTONUP => {
                            let picked = {
                                let st = state.borrow();
                                st.hit_row(x, y).map(|row| {
                                    (
                                        row,
                                        st.target_hwnd,
                                        st.target_pid,
                                        st.page().get(row).cloned(),
                                    )
                                })
                            };
                            let _ = ShowWindow(hwnd, SW_HIDE);
                            if let Some((row, target_hwnd, pid, maybe_layout)) = picked {
                                if let Some(layout) = maybe_layout {
                                    apply_keyboard_layout(target_hwnd, pid, layout.hkl);
                                } else if row == usize::MAX {
                                    crate::sysinfo::open_input_method_switcher();
                                }
                            }
                            return LRESULT(0);
                        }
                        WM_PAINT => {
                            let mut ps = PAINTSTRUCT::default();
                            let hdc = BeginPaint(hwnd, &mut ps);
                            let mut rc = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rc);
                            let st = state.borrow().clone();
                            let pw = rc.right.saturating_sub(rc.left);
                            let ph = rc.bottom.saturating_sub(rc.top);
                            if !(1..=4096).contains(&pw)
                                || !(1..=4096).contains(&ph)
                                || hdc.is_invalid()
                            {
                                let _ = EndPaint(hwnd, &ps);
                                return LRESULT(0);
                            }

                            let scale = st.scale;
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
                                        paint_ime_bg(pixels, pw as usize, ph as usize, scale, &st);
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
                                            let mut u16s: Vec<u16> = text.encode_utf16().collect();
                                            let mut mr = r;
                                            let _ = DrawTextW(dc, &mut u16s, &mut mr, flags);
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

                                        let muted = if st.dark {
                                            COLORREF(0x00A6ABB6)
                                        } else {
                                            COLORREF(0x00666B75)
                                        };
                                        text("输入法切换", 14, 8, 214, 28, 11, 600, muted, DT_LEFT);
                                        for (i, item) in st.page().iter().enumerate() {
                                            let top = ROW_START_Y + i as i32 * ROW_H;
                                            text(
                                                &item.badge,
                                                16,
                                                top,
                                                46,
                                                top + ROW_H - 4,
                                                13,
                                                700,
                                                fg,
                                                DT_CENTER,
                                            );
                                            text(
                                                &item.name,
                                                52,
                                                top,
                                                202,
                                                top + ROW_H - 4,
                                                12,
                                                if item.active { 600 } else { 400 },
                                                fg,
                                                DT_LEFT,
                                            );
                                            if item.active {
                                                text(
                                                    "●",
                                                    204,
                                                    top,
                                                    218,
                                                    top + ROW_H - 4,
                                                    10,
                                                    600,
                                                    COLORREF(0x00F6823B),
                                                    DT_CENTER,
                                                );
                                            }
                                        }
                                        let footer_y =
                                            ROW_START_Y + st.page().len() as i32 * ROW_H + 4;
                                        text(
                                            "切换下一输入法 (Win + Space)",
                                            14,
                                            footer_y,
                                            214,
                                            footer_y + 24,
                                            11,
                                            500,
                                            muted,
                                            DT_CENTER,
                                        );
                                        if st.acrylic
                                            && windows::Win32::Graphics::Gdi::GdiFlush().as_bool()
                                        {
                                            let data = std::slice::from_raw_parts_mut(
                                                bits.cast::<u8>(),
                                                (pw as usize) * (ph as usize) * 4,
                                            );
                                            crate::tray_popup::repair_alpha(data, 168);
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
                lpfnWndProc: Some(imeswitcherpopup_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("Windows11DockImeSwitcherPopup"),
                WS_POPUP,
                0,
                0,
                220,
                140,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW ImeSwitcherPopup: {e}")))?;

            let state = Rc::new(RefCell::new(ImePopupState::default()));
            let raw = Rc::into_raw(Rc::clone(&state));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != raw as isize {
                drop(Rc::from_raw(raw));
                let _ = DestroyWindow(hwnd);
                return Err(Win32Error::Api(
                    "failed to attach ImeSwitcherPopup state".into(),
                ));
            }

            let round = DWMWCP_ROUND;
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
    pub fn toggle(
        &mut self,
        dock_hwnd: usize,
        anchor_x: i32,
        anchor_y: i32,
        monitor: MonitorRect,
        dark: bool,
    ) {
        if self.is_visible() {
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

            let fg = GetForegroundWindow();
            let target_hwnd = if fg.0 as usize != dock_hwnd && fg.0 as usize != self.hwnd {
                fg.0 as usize
            } else {
                0
            };
            let mut pid = 0;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            let layouts = enumerate_ime_layouts(target_hwnd);
            if layouts.is_empty() || target_hwnd == 0 || pid == 0 || pid == std::process::id() {
                crate::sysinfo::open_input_method_switcher();
                return;
            }
            let dpi = crate::tray_popup::monitor_scale(anchor_x, anchor_y);
            let available = anchor_y
                .saturating_sub(monitor.top)
                .saturating_sub(8 + (12. * dpi).round() as i32)
                .clamp(1, 4096);
            let capacity = (((available as f32 / dpi) as i32 - 70) / ROW_H).clamp(1, 12) as usize;
            let logical_w = 228.;
            let logical_h = (ROW_START_Y + layouts.len().min(capacity) as i32 * ROW_H + 36) as f32;

            let hwnd = HWND(self.hwnd as *mut _);
            let scale = dpi.min(crate::tray_popup::fit_scale(
                (228, logical_h as i32),
                (monitor.width.saturating_sub(16).max(1), available),
            ));
            let sc = |v: f32| (v * scale).round() as i32;
            let (left, w) =
                crate::tray_popup::axis(monitor.left, monitor.width, anchor_x, sc(logical_w), true);
            let (top, h) = crate::tray_popup::axis(
                monitor.top,
                monitor.height,
                anchor_y.saturating_sub(sc(12.)),
                sc(logical_h),
                false,
            );
            {
                let mut st = self.state.borrow_mut();
                st.target_pid = pid;
                st.capacity = capacity;
                st.offset = layouts
                    .iter()
                    .position(|l| l.active)
                    .unwrap_or(0)
                    .min(layouts.len().saturating_sub(capacity));
                st.layouts = layouts;
                st.target_hwnd = target_hwnd;
                st.hovered = None;
                st.tracking_leave = false;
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

            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                w,
                h,
                Default::default(),
            );
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        #[cfg(not(windows))]
        let _ = (dock_hwnd, anchor_x, anchor_y, monitor, dark);
        self.visible = true;
    }
}

impl Drop for ImeSwitcherPopup {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImeLayoutOption {
    pub hkl: usize,
    pub badge: String,
    pub name: String,
    pub active: bool,
}
#[cfg(any(windows, test))]
const ROW_START_Y: i32 = 34;
#[cfg(any(windows, test))]
const ROW_H: i32 = 34;
#[cfg(windows)]
#[derive(Clone, Default)]
struct ImePopupState {
    target_pid: u32,
    offset: usize,
    capacity: usize,
    layouts: Vec<ImeLayoutOption>,
    target_hwnd: usize,
    dark: bool,
    acrylic: bool,
    scale: f32,
    hovered: Option<usize>,
    tracking_leave: bool,
}
#[cfg(windows)]
impl ImePopupState {
    fn page(&self) -> &[ImeLayoutOption] {
        &self.layouts[self.offset.min(self.layouts.len())
            ..(self.offset + self.capacity).min(self.layouts.len())]
    }
    fn hit_row(&self, x: i32, y: i32) -> Option<usize> {
        layout_hit(self.scale, self.page().len(), x, y)
    }
}
#[cfg(any(windows, test))]
fn layout_hit(scale: f32, count: usize, x: i32, y: i32) -> Option<usize> {
    let sc = |v: i32| (v as f32 * scale).round() as i32;
    if !(sc(8)..sc(8) + sc(228) - sc(16)).contains(&x) {
        return None;
    }
    for i in 0..count {
        let top = sc(ROW_START_Y + i as i32 * ROW_H);
        if (top..top + sc(ROW_H - 4)).contains(&y) {
            return Some(i);
        }
    }
    let footer = sc(ROW_START_Y + count as i32 * ROW_H + 4);
    (footer..footer + sc(24)).contains(&y).then_some(usize::MAX)
}
#[test]
fn layout_gaps_are_inert() {
    assert_eq!(layout_hit(1.5, 2, 12, 51), Some(0));
    assert_eq!(layout_hit(1.5, 2, 11, 51), None);
    assert_eq!(layout_hit(1.5, 2, 12, 96), None);
    assert_eq!(layout_hit(1.5, 2, 12, 102), Some(1));
    assert_eq!(layout_hit(1.5, 2, 12, 159), Some(usize::MAX));
}
#[cfg(windows)]
fn paint_ime_bg(buf: &mut [u8], bw: usize, bh: usize, scale: f32, st: &ImePopupState) {
    let sc = |v: i32| (v as f32 * scale).round() as usize;
    let bg = if st.dark {
        [36, 30, 28, 255]
    } else {
        [250, 246, 245, 255]
    };
    let hover_bg = if st.dark {
        [64, 57, 54, 255]
    } else {
        [230, 226, 223, 255]
    };
    let active_bg = if st.dark {
        [54, 47, 44, 255]
    } else {
        [238, 234, 231, 255]
    };
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }
    for (i, item) in st.page().iter().enumerate() {
        let top = ROW_START_Y + i as i32 * ROW_H;
        if st.hovered == Some(i) || item.active {
            fill_rr(
                buf,
                bw,
                bh,
                sc(8),
                sc(top),
                bw.saturating_sub(sc(16)),
                sc(ROW_H - 4),
                sc(7),
                if st.hovered == Some(i) {
                    hover_bg
                } else {
                    active_bg
                },
            );
        }
    }
    let footer_y = ROW_START_Y + st.page().len() as i32 * ROW_H + 4;
    if st.hovered == Some(usize::MAX) {
        fill_rr(
            buf,
            bw,
            bh,
            sc(8),
            sc(footer_y),
            bw.saturating_sub(sc(16)),
            sc(24),
            sc(7),
            hover_bg,
        );
    }
}
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn fill_rr(
    buf: &mut [u8],
    bw: usize,
    bh: usize,
    left: usize,
    top: usize,
    rw: usize,
    rh: usize,
    radius: usize,
    color: [u8; 4],
) {
    let r = radius.min(rw / 2).min(rh / 2) as isize;
    let r2 = r * r;
    for dy in 0..rh {
        let y = top + dy;
        if y >= bh {
            continue;
        }
        for dx in 0..rw {
            let x = left + dx;
            if x >= bw {
                continue;
            }
            let cx = if (dx as isize) < r {
                r - 1 - dx as isize
            } else if dx >= rw - r as usize {
                (dx - (rw - r as usize)) as isize
            } else {
                0
            };
            let cy = if (dy as isize) < r {
                r - 1 - dy as isize
            } else if dy >= rh - r as usize {
                (dy - (rh - r as usize)) as isize
            } else {
                0
            };
            if cx * cx + cy * cy <= r2 {
                let off = (y * bw + x) * 4;
                if off + 4 <= buf.len() {
                    buf[off..off + 4].copy_from_slice(&color);
                }
            }
        }
    }
}

#[cfg(windows)]
fn enumerate_ime_layouts(target_hwnd: usize) -> Vec<ImeLayoutOption> {
    use windows::Win32::{
        Foundation::HWND,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::GetWindowThreadProcessId},
    };
    unsafe {
        let tid = if target_hwnd != 0 {
            GetWindowThreadProcessId(HWND(target_hwnd as *mut _), None)
        } else {
            0
        };
        let active_hkl = GetKeyboardLayout(tid).0 as usize;
        let count = GetKeyboardLayoutList(None);
        if count <= 0 {
            return Vec::new();
        }
        let mut hkls = vec![HKL::default(); count.min(256) as usize];
        let got = GetKeyboardLayoutList(Some(&mut hkls)).max(0) as usize;
        hkls.truncate(got);
        hkls.into_iter()
            .filter(|h| !h.0.is_null())
            .map(|h| {
                let raw = h.0 as usize;
                let lang_id = raw as u16;
                let primary = lang_id & 0x3ff;
                let (badge, name): (String, String) = match primary {
                    4 => (
                        "中".into(),
                        if lang_id == 0x0404 {
                            "中文 (繁体)"
                        } else {
                            "中文"
                        }
                        .into(),
                    ),
                    9 => ("英".into(), "English".into()),
                    17 => ("日".into(), "日本語 (IME)".into()),
                    18 => ("한".into(), "한국어 (IME)".into()),
                    _ => (
                        format!("{:02X}", primary),
                        format!("Keyboard 0x{:04X}", lang_id),
                    ),
                };
                ImeLayoutOption {
                    hkl: raw,
                    badge,
                    name: format!("{name} · {:08X}", raw as u32),
                    active: raw == active_hkl,
                }
            })
            .collect()
    }
}
#[cfg(windows)]
fn apply_keyboard_layout(target_hwnd: usize, pid: u32, hkl: usize) {
    use windows::Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::*,
    };
    unsafe {
        let h = HWND(target_hwnd as *mut _);
        if !crate::window_matches_process(target_hwnd as u64, pid) {
            return;
        }
        let _ = SetForegroundWindow(h);
        if GetForegroundWindow() != h {
            return;
        }
        if enumerate_ime_layouts(target_hwnd)
            .iter()
            .any(|l| l.hkl == hkl)
        {
            let tid = GetWindowThreadProcessId(h, None);
            let mut gui = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let dest = if tid != 0
                && GetGUIThreadInfo(tid, &mut gui).is_ok()
                && crate::window_matches_process(gui.hwndFocus.0 as u64, pid)
            {
                gui.hwndFocus
            } else {
                h
            };
            if PostMessageW(
                Some(dest),
                WM_INPUTLANGCHANGEREQUEST,
                WPARAM(0),
                LPARAM(hkl as isize),
            )
            .is_ok()
            {
                return;
            }
        }
    }
    crate::sysinfo::open_input_method_switcher();
}
