//! Built-in native Windows 11 frosted Acrylic System Tray Drawer popup.
//!
//! Completely replaces Windows 11's `TopLevelWindowForOverflowXamlIsland` so clicking `▲`
//! opens instantaneously right above our Dock with **zero bottom-right screen flash**.

use crate::systray::{dispatch_tray_click, TrayClickKind, TrayIconEntry};
use crate::{MonitorRect, Win32Error};

/// Built-in native grid popup displaying all active system tray icons captured by `SystemTrayHost`.
pub struct TrayDrawerPopup {
    #[cfg(windows)]
    hwnd: usize,
    #[cfg(windows)]
    state_ptr: usize,
    visible: bool,
}

impl TrayDrawerPopup {
    pub fn new() -> Result<Self, Win32Error> {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
                DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            };
            use windows::Win32::Graphics::Gdi::{
                BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW,
                DeleteDC, DeleteObject, DrawTextW, EndPaint, InvalidateRect, SelectObject,
                SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
                DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS,
                DT_SINGLELINE, DT_VCENTER, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY,
                TRANSPARENT,
            };
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::Controls::WM_MOUSELEAVE;
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
            };
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
                RegisterClassW, SetWindowLongPtrW, ShowWindow, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW,
                GWLP_USERDATA, SW_HIDE, WA_INACTIVE, WM_ACTIVATE, WM_DESTROY, WM_ERASEBKGND,
                WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP,
                WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            };

            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW tray drawer: {e}")))?;
            let class_name = w!("Windows11DockTrayDrawer");

            unsafe extern "system" fn drawer_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DrawerState;
                if !ptr.is_null() {
                    let st = &mut *ptr;
                    match msg {
                        WM_ERASEBKGND => return LRESULT(1),
                        WM_ACTIVATE => {
                            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                                st.visible = false;
                                st.hovered = None;
                            }
                            return LRESULT(0);
                        }
                        WM_KEYDOWN => {
                            if wparam.0 as u16 == VK_ESCAPE.0 {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                                st.visible = false;
                                st.hovered = None;
                            }
                            return LRESULT(0);
                        }
                        WM_MOUSEMOVE => {
                            if !st.tracking_leave {
                                let mut tme = TRACKMOUSEEVENT {
                                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                    dwFlags: TME_LEAVE,
                                    hwndTrack: hwnd,
                                    dwHoverTime: 0,
                                };
                                if TrackMouseEvent(&mut tme).is_ok() {
                                    st.tracking_leave = true;
                                }
                            }
                            let x = (lparam.0 & 0xFFFF) as i16 as i32;
                            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                            let next = st.hit_test(x, y);
                            if st.hovered != next {
                                st.hovered = next;
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                            return LRESULT(0);
                        }
                        WM_MOUSELEAVE => {
                            st.tracking_leave = false;
                            if st.hovered.take().is_some() {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                            return LRESULT(0);
                        }
                        WM_LBUTTONUP => {
                            let x = (lparam.0 & 0xFFFF) as i16 as i32;
                            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                            if let Some(idx) = st.hit_test(x, y) {
                                if let Some(icon) = st.icons.get(idx).cloned() {
                                    let (sx, sy) = client_to_screen(hwnd, x, y);
                                    let _ = ShowWindow(hwnd, SW_HIDE);
                                    st.visible = false;
                                    dispatch_tray_click(&icon, TrayClickKind::LeftClick, sx, sy);
                                }
                            }
                            return LRESULT(0);
                        }
                        WM_LBUTTONDBLCLK => {
                            let x = (lparam.0 & 0xFFFF) as i16 as i32;
                            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                            if let Some(idx) = st.hit_test(x, y) {
                                if let Some(icon) = st.icons.get(idx).cloned() {
                                    let (sx, sy) = client_to_screen(hwnd, x, y);
                                    let _ = ShowWindow(hwnd, SW_HIDE);
                                    st.visible = false;
                                    dispatch_tray_click(&icon, TrayClickKind::DoubleClick, sx, sy);
                                }
                            }
                            return LRESULT(0);
                        }
                        WM_RBUTTONUP => {
                            let x = (lparam.0 & 0xFFFF) as i16 as i32;
                            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                            if let Some(idx) = st.hit_test(x, y) {
                                if let Some(icon) = st.icons.get(idx).cloned() {
                                    let (sx, sy) = client_to_screen(hwnd, x, y);
                                    let _ = ShowWindow(hwnd, SW_HIDE);
                                    st.visible = false;
                                    dispatch_tray_click(&icon, TrayClickKind::RightClick, sx, sy);
                                }
                            }
                            return LRESULT(0);
                        }
                        WM_PAINT => {
                            let mut ps = PAINTSTRUCT::default();
                            let hdc = BeginPaint(hwnd, &mut ps);
                            let mut rc = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rc);
                            let w = (rc.right - rc.left).max(1);
                            let h = (rc.bottom - rc.top).max(1);

                            let mem_dc = CreateCompatibleDC(Some(hdc));
                            if !mem_dc.is_invalid() {
                                let bmi = BITMAPINFO {
                                    bmiHeader: BITMAPINFOHEADER {
                                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                        biWidth: w,
                                        biHeight: -h,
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
                                        let pixels = std::slice::from_raw_parts_mut(
                                            bits as *mut u8,
                                            (w as usize) * (h as usize) * 4,
                                        );
                                        paint_drawer_pixels(pixels, w as usize, h as usize, st);

                                        // Draw crisp text labels (footer tooltip or empty prompt).
                                        let font = CreateFontW(
                                            -13,
                                            0,
                                            0,
                                            0,
                                            500,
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
                                        let old_font = SelectObject(mem_dc, HGDIOBJ(font.0));
                                        SetBkMode(mem_dc, TRANSPARENT);
                                        let text_color = if st.dark {
                                            COLORREF(0x00F2F4F8)
                                        } else {
                                            COLORREF(0x0022262E)
                                        };
                                        SetTextColor(mem_dc, text_color);

                                        if st.icons.is_empty() {
                                            let mut msg_u16: Vec<u16> =
                                                "暂无隐藏托盘应用".encode_utf16().collect();
                                            let mut text_rc = RECT {
                                                left: 10,
                                                top: 10,
                                                right: w - 10,
                                                bottom: h - 10,
                                            };
                                            let _ = DrawTextW(
                                                mem_dc,
                                                &mut msg_u16,
                                                &mut text_rc,
                                                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                                            );
                                        } else {
                                            // Draw fallback initials for any icon without a bitmap.
                                            for (idx, icon) in st.icons.iter().enumerate() {
                                                if icon.icon.is_none() {
                                                    let (cx, cy) = cell_origin(idx);
                                                    let ch = icon
                                                        .tooltip
                                                        .chars()
                                                        .next()
                                                        .unwrap_or('•')
                                                        .to_string();
                                                    let mut u16s: Vec<u16> =
                                                        ch.encode_utf16().collect();
                                                    let mut cell_rc = RECT {
                                                        left: cx,
                                                        top: cy,
                                                        right: cx + CELL_SIZE,
                                                        bottom: cy + CELL_SIZE,
                                                    };
                                                    let _ = DrawTextW(
                                                        mem_dc,
                                                        &mut u16s,
                                                        &mut cell_rc,
                                                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                                                    );
                                                }
                                            }
                                            // Footer tooltip for hovered tray app.
                                            let footer = st
                                                .hovered
                                                .and_then(|i| st.icons.get(i))
                                                .map(|it| {
                                                    if it.tooltip.is_empty() {
                                                        "托盘应用"
                                                    } else {
                                                        it.tooltip.as_str()
                                                    }
                                                })
                                                .unwrap_or("左键打开 · 右键菜单");
                                            let mut footer_u16: Vec<u16> =
                                                footer.encode_utf16().collect();
                                            let mut footer_rc = RECT {
                                                left: 10,
                                                top: h - FOOTER_H,
                                                right: w - 10,
                                                bottom: h - 4,
                                            };
                                            let _ = DrawTextW(
                                                mem_dc,
                                                &mut footer_u16,
                                                &mut footer_rc,
                                                DT_CENTER
                                                    | DT_VCENTER
                                                    | DT_SINGLELINE
                                                    | DT_END_ELLIPSIS,
                                            );
                                        }

                                        let _ = SelectObject(mem_dc, old_font);
                                        let _ = DeleteObject(HGDIOBJ(font.0));
                                        let _ = BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
                                        let _ = SelectObject(mem_dc, old_bm);
                                    }
                                    let _ = DeleteObject(HGDIOBJ(hbm.0));
                                }
                                let _ = DeleteDC(mem_dc);
                            }

                            let _ = EndPaint(hwnd, &ps);
                            return LRESULT(0);
                        }
                        WM_DESTROY => {
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                            drop(Box::from_raw(ptr));
                            return LRESULT(0);
                        }
                        _ => {}
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: Some(drawer_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("Windows11DockTrayDrawer"),
                WS_POPUP,
                0,
                0,
                220,
                120,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW tray drawer: {e}")))?;

            let st = Box::into_raw(Box::new(DrawerState::default()));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, st as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != st as isize {
                drop(Box::from_raw(st));
                let _ = DestroyWindow(hwnd);
                return Err(Win32Error::Api("failed to attach tray drawer state".into()));
            }

            let round = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round as *const _ as *const c_void,
                std::mem::size_of_val(&round) as u32,
            );
            let dark_mode: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_mode as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
            // Windows 11 Transient Acrylic backdrop (DWMSBT_TRANSIENTWINDOW = 3)
            let backdrop: u32 = 3;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
            let border: u32 = 0x004A4D56;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );

            Ok(Self {
                hwnd: hwnd.0 as usize,
                state_ptr: st as usize,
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
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            let _ = ShowWindow(HWND(self.hwnd as *mut c_void), SW_HIDE);
            let st = &mut *(self.state_ptr as *mut DrawerState);
            st.visible = false;
            st.hovered = None;
        }
        self.visible = false;
    }

    /// Shows (or toggles off if already open) the built-in system tray icon drawer anchored
    /// directly above `(anchor_x, anchor_y)` on `monitor`, with **zero Explorer flash**.
    pub fn toggle(
        &mut self,
        icons: Vec<TrayIconEntry>,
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
            use windows::Win32::Foundation::HWND;
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
            };
            use windows::Win32::Graphics::Gdi::InvalidateRect;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetForegroundWindow, SetWindowPos, ShowWindow, HWND_TOPMOST, SW_SHOW,
            };

            let (w, h) = drawer_dimensions(icons.len());
            let mut left = anchor_x.saturating_sub(w / 2);
            let mut top = anchor_y.saturating_sub(h).saturating_sub(14);
            let right = monitor.left.saturating_add(monitor.width);
            let bottom = monitor.top.saturating_add(monitor.height);
            left = left.clamp(monitor.left + 8, right.saturating_sub(w + 8).max(monitor.left));
            top = top.clamp(monitor.top + 8, bottom.saturating_sub(h + 8).max(monitor.top));

            let st = &mut *(self.state_ptr as *mut DrawerState);
            st.icons = icons;
            st.dark = dark;
            st.hovered = None;
            st.visible = true;

            let hwnd = HWND(self.hwnd as *mut c_void);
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
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), left, top, w, h, Default::default());
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }

        #[cfg(not(windows))]
        {
            let _ = (icons, anchor_x, anchor_y, monitor, dark);
        }

        self.visible = true;
    }
}

impl Drop for TrayDrawerPopup {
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

const COLS: i32 = 5;
const CELL_SIZE: i32 = 42;
const CELL_GAP: i32 = 4;
const PAD: i32 = 10;
const FOOTER_H: i32 = 24;
const ICON_DRAW_SIZE: i32 = 24;

#[cfg(any(windows, test))]
fn drawer_dimensions(count: usize) -> (i32, i32) {
    if count == 0 {
        return (180, 62);
    }
    let cols = (count as i32).min(COLS).max(2);
    let rows = ((count as i32) + COLS - 1) / COLS;
    let w = PAD * 2 + cols * CELL_SIZE + (cols - 1) * CELL_GAP;
    let h = PAD * 2 + rows * CELL_SIZE + (rows - 1) * CELL_GAP + FOOTER_H;
    (w.max(150), h)
}

#[cfg(any(windows, test))]
fn cell_origin(index: usize) -> (i32, i32) {
    let col = (index as i32) % COLS;
    let row = (index as i32) / COLS;
    let x = PAD + col * (CELL_SIZE + CELL_GAP);
    let y = PAD + row * (CELL_SIZE + CELL_GAP);
    (x, y)
}

#[cfg(windows)]
#[derive(Default)]
struct DrawerState {
    icons: Vec<TrayIconEntry>,
    hovered: Option<usize>,
    dark: bool,
    visible: bool,
    tracking_leave: bool,
}

#[cfg(windows)]
impl DrawerState {
    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        for idx in 0..self.icons.len() {
            let (cx, cy) = cell_origin(idx);
            if x >= cx && x < cx + CELL_SIZE && y >= cy && y < cy + CELL_SIZE {
                return Some(idx);
            }
        }
        None
    }
}

#[cfg(windows)]
unsafe fn client_to_screen(hwnd: windows::Win32::Foundation::HWND, x: i32, y: i32) -> (i32, i32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    let mut pt = POINT { x, y };
    let _ = ClientToScreen(hwnd, &mut pt);
    (pt.x, pt.y)
}

/// Software-composites crisp rounded hover pills and premultiplied BGRA tray icons onto a 32-bit DIB.
#[cfg(windows)]
fn paint_drawer_pixels(buf: &mut [u8], width: usize, height: usize, st: &DrawerState) {
    let bg: [u8; 4] = if st.dark {
        [0x24, 0x1E, 0x1C, 0xFF] // BGRA dark slate
    } else {
        [0xFA, 0xF6, 0xF5, 0xFF] // BGRA light frost
    };
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }

    // Subtle divider line above footer tooltip.
    if !st.icons.is_empty() && height > (FOOTER_H as usize + 2) {
        let div_y = height - FOOTER_H as usize;
        let div_px: [u8; 4] = if st.dark {
            [0x3E, 0x39, 0x37, 0xFF]
        } else {
            [0xE2, 0xDD, 0xDA, 0xFF]
        };
        for x in 10..width.saturating_sub(10) {
            let off = (div_y * width + x) * 4;
            if off + 4 <= buf.len() {
                buf[off..off + 4].copy_from_slice(&div_px);
            }
        }
    }

    for (idx, entry) in st.icons.iter().enumerate() {
        let (cx, cy) = cell_origin(idx);
        if st.hovered == Some(idx) {
            let hover_bg: [u8; 4] = if st.dark {
                [0x42, 0x3B, 0x38, 0xFF]
            } else {
                [0xE8, 0xE3, 0xE0, 0xFF]
            };
            fill_rounded_rect(
                buf,
                width,
                height,
                cx as usize,
                cy as usize,
                CELL_SIZE as usize,
                CELL_SIZE as usize,
                8,
                hover_bg,
            );
        }

        if let Some(bmp) = &entry.icon {
            let ix = cx + (CELL_SIZE - ICON_DRAW_SIZE) / 2;
            let iy = cy + (CELL_SIZE - ICON_DRAW_SIZE) / 2;
            blit_premul_scaled(
                buf,
                width,
                height,
                bmp,
                ix as usize,
                iy as usize,
                ICON_DRAW_SIZE as usize,
            );
        }
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect(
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
fn blit_premul_scaled(
    dst: &mut [u8],
    dst_w: usize,
    dst_h: usize,
    src: &dock_core::IconBitmap,
    dx: usize,
    dy: usize,
    target_dim: usize,
) {
    let sw = src.width as usize;
    let sh = src.height as usize;
    if sw == 0 || sh == 0 || target_dim == 0 {
        return;
    }
    for py in 0..target_dim {
        let ty = dy + py;
        if ty >= dst_h {
            continue;
        }
        let sy = (py * sh) / target_dim;
        for px in 0..target_dim {
            let tx = dx + px;
            if tx >= dst_w {
                continue;
            }
            let sx = (px * sw) / target_dim;
            let soff = (sy * sw + sx) * 4;
            let doff = (ty * dst_w + tx) * 4;
            if soff + 4 > src.premultiplied_bgra.len() || doff + 4 > dst.len() {
                continue;
            }
            let sb = src.premultiplied_bgra[soff] as u32;
            let sg = src.premultiplied_bgra[soff + 1] as u32;
            let sr = src.premultiplied_bgra[soff + 2] as u32;
            let sa = src.premultiplied_bgra[soff + 3] as u32;
            let inv_a = 255 - sa;
            dst[doff] = (sb + (dst[doff] as u32 * inv_a) / 255).min(255) as u8;
            dst[doff + 1] = (sg + (dst[doff + 1] as u32 * inv_a) / 255).min(255) as u8;
            dst[doff + 2] = (sr + (dst[doff + 2] as u32 * inv_a) / 255).min(255) as u8;
            dst[doff + 3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_drawer_grid_layout_scales_cleanly() {
        assert_eq!(drawer_dimensions(0), (180, 62));
        let (w5, h5) = drawer_dimensions(5);
        let (w10, h10) = drawer_dimensions(10);
        assert_eq!(w5, w10);
        assert!(h10 > h5);
        assert_eq!(cell_origin(0), (PAD, PAD));
        assert_eq!(cell_origin(5), (PAD, PAD + CELL_SIZE + CELL_GAP));
    }
}
