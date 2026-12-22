//! Built-in native Windows 11 frosted Acrylic System Tray Drawer popup.
//!
//! Completely replaces Windows 11's `TopLevelWindowForOverflowXamlIsland` so clicking `▲`
//! opens instantaneously right above our Dock with **zero bottom-right screen flash**.

use crate::systray::TrayIconEntry;
#[cfg(windows)]
use crate::systray::{dispatch_tray_click, is_shared_system_host, process_exe_path, TrayClickKind};
use crate::{MonitorRect, Win32Error};
#[cfg(windows)]
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[cfg(windows)]
pub(crate) fn monitor_scale(x: i32, y: i32) -> f32 {
    use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTONEAREST};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let (mut dpi, mut dy) = (96, 96);
    unsafe {
        let mon = MonitorFromPoint(
            windows::Win32::Foundation::POINT { x, y },
            MONITOR_DEFAULTTONEAREST,
        );
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
    }
    dpi.clamp(96, 480) as f32 / 96.
}

#[cfg(any(windows, test))]
pub(crate) fn fit_scale(logical: (i32, i32), physical: (i32, i32)) -> f32 {
    (physical.0 as f32 / logical.0.max(1) as f32)
        .min(physical.1 as f32 / logical.1.max(1) as f32)
        .clamp(0., 5.)
}

// GDI may zero the alpha channel of glyphs. Only the marked background
// should show the backdrop, even if icon pixels happen to have the same RGB.
#[cfg(any(windows, test))]
pub(crate) fn repair_alpha(data: &mut [u8], alpha: u8) {
    let Some(bg) = data.first_chunk::<4>().copied() else {
        return;
    };
    for px in data.chunks_exact_mut(4) {
        if px == bg {
            for c in &mut px[..3] {
                *c = (*c as u16 * alpha as u16 / 255) as u8;
            }
            px[3] = alpha;
        } else {
            px[3] = 255;
        }
    }
}

/// Built-in native grid popup displaying all active system tray icons captured by `SystemTrayHost`.
pub struct TrayDrawerPopup {
    #[cfg(windows)]
    hwnd: usize,
    #[cfg(windows)]
    state: Rc<RefCell<DrawerState>>,
    #[cfg(windows)]
    highres_cache: HashMap<String, Option<Rc<dock_core::IconBitmap>>>,
    visible: bool,
}

impl TrayDrawerPopup {
    pub fn new() -> Result<Self, Win32Error> {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{
                COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
            };
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_SYSTEMBACKDROP_TYPE,
                DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            };
            use windows::Win32::Graphics::Gdi::{
                BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC,
                DeleteObject, EndPaint, InvalidateRect, SelectObject, SetBkMode, SetTextColor,
                BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, DEFAULT_CHARSET,
                DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE,
                DT_VCENTER, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
            };
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::Controls::WM_MOUSELEAVE;
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
            };
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
                KillTimer, RegisterClassW, SetTimer, SetWindowLongPtrW, ShowWindow, CS_DBLCLKS,
                CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, SW_HIDE, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE,
                WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOUSEMOVE,
                WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            };

            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW tray drawer: {e}")))?;
            let class_name = w!("Windows11DockTrayDrawer");

            unsafe fn drawer_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<DrawerState>;
                if !ptr.is_null() {
                    if msg == WM_NCDESTROY {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        drop(Rc::from_raw(ptr));
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                    // Window messages can nest during ShowWindow, BeginPaint or callbacks.
                    Rc::increment_strong_count(ptr);
                    let state = Rc::from_raw(ptr);
                    let hide = || {
                        let _ = KillTimer(Some(hwnd), 1);
                        state.borrow_mut().reset();
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    };
                    let point = || {
                        let x = lparam.0 as i16 as i32;
                        let y = (lparam.0 >> 16) as i16 as i32;
                        (x, y)
                    };
                    match msg {
                        WM_ERASEBKGND => return LRESULT(1),
                        WM_ACTIVATE if (wparam.0 & 0xffff) as u32 == WA_INACTIVE => {
                            hide();
                            return LRESULT(0);
                        }
                        WM_CLOSE | WM_KEYDOWN => {
                            if msg == WM_CLOSE || wparam.0 as u16 == VK_ESCAPE.0 {
                                hide();
                            }
                            return LRESULT(0);
                        }
                        WM_MOUSEWHEEL => {
                            let mut st = state.borrow_mut();
                            st.offset = scroll_page(
                                st.offset,
                                st.capacity,
                                st.icons.len(),
                                (wparam.0 >> 16) as i16,
                            );
                            st.hovered = None;
                            st.pending = None;
                            drop(st);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            return LRESULT(0);
                        }
                        WM_MOUSEMOVE | WM_MOUSELEAVE => {
                            if msg == WM_MOUSEMOVE && !state.borrow().tracking_leave {
                                let mut tme = TRACKMOUSEEVENT {
                                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                    dwFlags: TME_LEAVE,
                                    hwndTrack: hwnd,
                                    dwHoverTime: 0,
                                };
                                let tracked = TrackMouseEvent(&mut tme).is_ok();
                                state.borrow_mut().tracking_leave = tracked;
                            }
                            let (x, y) = point();
                            let mut st = state.borrow_mut();
                            let next = if msg == WM_MOUSELEAVE {
                                st.tracking_leave = false;
                                None
                            } else {
                                st.hit_test(x, y)
                            };
                            if st.hovered != next {
                                st.hovered = next;
                                drop(st);
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                            return LRESULT(0);
                        }
                        WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP | WM_TIMER => {
                            let (icon, kind, sx, sy) = if msg == WM_TIMER {
                                if wparam.0 != 1 {
                                    return LRESULT(0);
                                }
                                let _ = KillTimer(Some(hwnd), 1);
                                let Some((icon, x, y)) = state.borrow_mut().pending.take() else {
                                    return LRESULT(0);
                                };
                                (icon, TrayClickKind::LeftClick, x, y)
                            } else {
                                let (x, y) = point();
                                let icon = {
                                    let st = state.borrow();
                                    st.hit_test(x, y).and_then(|i| st.page().get(i)).cloned()
                                };
                                let Some(icon) = icon else { return LRESULT(0) };
                                let (sx, sy) = client_to_screen(hwnd, x, y);
                                let kind = match msg {
                                    WM_LBUTTONUP => {
                                        let delay=windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime();
                                        if SetTimer(Some(hwnd), 1, delay, None) != 0 {
                                            state.borrow_mut().pending = Some((icon, sx, sy));
                                            return LRESULT(0);
                                        }
                                        TrayClickKind::LeftClick
                                    }
                                    WM_LBUTTONDBLCLK => TrayClickKind::DoubleClick,
                                    _ => TrayClickKind::RightClick,
                                };
                                (icon, kind, sx, sy)
                            };
                            if crate::window_matches_process(icon.hwnd, icon.owner_pid) {
                                let _=windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(icon.owner_pid);
                            }
                            hide();
                            dispatch_tray_click(&icon, kind, sx, sy);
                            return LRESULT(0);
                        }
                        WM_PAINT => {
                            let mut ps = PAINTSTRUCT::default();
                            let hdc = BeginPaint(hwnd, &mut ps);
                            let mut rc = RECT::default();
                            let _ = GetClientRect(hwnd, &mut rc);
                            let snapshot = state.borrow().clone();
                            let st = &snapshot;
                            let (lw, lh) = st.logical;
                            let pw = rc.right.saturating_sub(rc.left);
                            let ph = rc.bottom.saturating_sub(rc.top);
                            if !(1..=1024).contains(&lw)
                                || !(1..=4096).contains(&lh)
                                || !(1..=4096).contains(&pw)
                                || !(1..=4096).contains(&ph)
                                || hdc.is_invalid()
                            {
                                let _ = EndPaint(hwnd, &ps);
                                return LRESULT(0);
                            }

                            // Render natively at true physical DPI pixels (1:1 BitBlt, zero StretchBlt blur!).
                            let scale = fit_scale((lw, lh), (pw, ph));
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
                                            bits as *mut u8,
                                            0,
                                            (pw as usize) * (ph as usize) * 4,
                                        );
                                        let pixels = std::slice::from_raw_parts_mut(
                                            bits as *mut u8,
                                            (pw as usize) * (ph as usize) * 4,
                                        );
                                        paint_drawer_pixels(
                                            pixels,
                                            pw as usize,
                                            ph as usize,
                                            scale,
                                            st,
                                        );

                                        // Crisp Per-Monitor DPI ClearType font.
                                        let font = CreateFontW(
                                            -sc(11).max(10),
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
                                            let mut text_rc = RECT {
                                                left: sc(PAD),
                                                top: sc(PAD),
                                                right: pw - sc(PAD),
                                                bottom: ph - sc(PAD),
                                            };
                                            let _ = crate::draw_text_safe(
                                                mem_dc,
                                                "暂无隐藏托盘应用",
                                                &mut text_rc,
                                                DT_CENTER
                                                    | windows::Win32::Graphics::Gdi::DT_NOPREFIX
                                                    | DT_VCENTER
                                                    | DT_SINGLELINE,
                                            );
                                        } else {
                                            for (idx, icon) in st.page().iter().enumerate() {
                                                if st.page_display_icon(idx).is_none() {
                                                    let (cx, cy) = cell_origin(idx);
                                                    let ch = icon
                                                        .tooltip
                                                        .chars()
                                                        .next()
                                                        .unwrap_or('•')
                                                        .to_string();
                                                    let mut cell_rc = RECT {
                                                        left: sc(cx),
                                                        top: sc(cy),
                                                        right: sc(cx + CELL_SIZE),
                                                        bottom: sc(cy + CELL_SIZE),
                                                    };
                                                    let _ = crate::draw_text_safe(
                                                        mem_dc,
                                                        &ch,
                                                        &mut cell_rc,
                                                        DT_CENTER
                                                            | windows::Win32::Graphics::Gdi::DT_NOPREFIX
                                                            | DT_VCENTER
                                                            | DT_SINGLELINE,
                                                    );
                                                }
                                            }
                                            let footer = st
                                                .hovered
                                                .and_then(|i| st.page().get(i))
                                                .map(|it| {
                                                    if it.tooltip.is_empty() {
                                                        "托盘应用"
                                                    } else {
                                                        it.tooltip.as_str()
                                                    }
                                                })
                                                .unwrap_or(if st.icons.len() > st.capacity {
                                                    "滚轮翻页 · 右键菜单"
                                                } else {
                                                    "左键打开 · 右键菜单"
                                                });
                                            let mut footer_rc = RECT {
                                                left: sc(PAD),
                                                top: ph - sc(FOOTER_H),
                                                right: pw - sc(PAD),
                                                bottom: ph - sc(3),
                                            };
                                            let _ = crate::draw_text_safe(
                                                mem_dc,
                                                footer,
                                                &mut footer_rc,
                                                DT_CENTER
                                                    | windows::Win32::Graphics::Gdi::DT_NOPREFIX
                                                    | DT_VCENTER
                                                    | DT_SINGLELINE
                                                    | DT_END_ELLIPSIS,
                                            );
                                        }

                                        let _ = SelectObject(mem_dc, old_font);
                                        let _ = DeleteObject(HGDIOBJ(font.0));
                                        if st.acrylic
                                            && windows::Win32::Graphics::Gdi::GdiFlush().as_bool()
                                        {
                                            let data = std::slice::from_raw_parts_mut(
                                                bits.cast::<u8>(),
                                                (pw as usize) * (ph as usize) * 4,
                                            );
                                            crate::tray_popup::repair_alpha(data, 144);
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
                style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
                lpfnWndProc: guarded_wnd_proc!(drawer_wnd_proc),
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

            let state = Rc::new(RefCell::new(DrawerState::default()));
            let st = Rc::into_raw(state.clone());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, st as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != st as isize {
                drop(Rc::from_raw(st));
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
            let border: u32 = 0x004A4D56;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &border as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );

            Ok(Self {
                hwnd: hwnd.0 as usize,
                state,
                highres_cache: HashMap::new(),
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
            let h = HWND(self.hwnd as *mut c_void);
            let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(Some(h), 1);
            let _ = ShowWindow(h, SW_HIDE);
            self.state.borrow_mut().reset();
        }
        self.visible = false;
    }

    #[cfg(windows)]
    pub fn refresh(&mut self, icons: Vec<TrayIconEntry>) {
        if !self.is_visible() {
            return;
        }
        let (x, y, m, dark) = {
            let st = self.state.borrow();
            if *st.icons == icons {
                return;
            }
            let Some((x, y, m)) = st.anchor else {
                return;
            };
            (x, y, m, st.dark)
        };
        self.present(icons, x, y, m, dark);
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
        self.present(icons, anchor_x, anchor_y, monitor, dark);
    }

    fn present(
        &mut self,
        mut icons: Vec<TrayIconEntry>,
        anchor_x: i32,
        anchor_y: i32,
        monitor: MonitorRect,
        dark: bool,
    ) {
        icons.truncate(512);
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

            let scale = monitor_scale(anchor_x, anchor_y);
            let available = anchor_y
                .saturating_sub(monitor.top)
                .saturating_sub(22)
                .clamp(1, 4096);
            let capacity = page_capacity(available, scale);
            let logical = drawer_dimensions(icons.len().min(capacity));
            let scale = scale.min(fit_scale(
                logical,
                (monitor.width.saturating_sub(16).max(1), available),
            ));
            let (left, w) = axis(
                monitor.left,
                monitor.width,
                anchor_x,
                (logical.0 as f32 * scale).round() as i32,
                true,
            );
            let (top, h) = axis(
                monitor.top,
                monitor.height,
                anchor_y.saturating_sub(14),
                (logical.1 as f32 * scale).round() as i32,
                false,
            );
            // Shell icon extraction can pump window messages. Keep RefCell borrows out of COM.
            let showing = self.is_visible();
            let mut pid_counts: HashMap<u32, usize> = HashMap::new();
            for entry in &icons {
                if entry.owner_pid != 0 {
                    *pid_counts.entry(entry.owner_pid).or_default() += 1;
                }
            }
            let mut display_icons = Vec::with_capacity(icons.len());
            for entry in &icons {
                let raw_dim = entry
                    .icon
                    .as_ref()
                    .map(|b| b.width.max(b.height))
                    .unwrap_or(0);
                let mut upgraded = None;
                if raw_dim <= 24
                    && entry.owner_pid != 0
                    && pid_counts.get(&entry.owner_pid) == Some(&1)
                    && crate::window_matches_process(entry.hwnd, entry.owner_pid)
                {
                    if let Some(exe) = process_exe_path(entry.owner_pid) {
                        if !is_shared_system_host(&exe) {
                            let key = exe.to_ascii_lowercase();
                            if self.highres_cache.len() >= 128
                                && !self.highres_cache.contains_key(&key)
                            {
                                self.highres_cache.clear();
                            }
                            upgraded = self
                                .highres_cache
                                .entry(key)
                                .or_insert_with(|| {
                                    crate::icons::extract_app_icon(&exe, 128)
                                        .filter(|bmp| {
                                            bmp.width > raw_dim
                                                && bmp.width <= 256
                                                && bmp.height <= 256
                                        })
                                        .map(Rc::new)
                                })
                                .clone();
                        }
                    }
                }
                display_icons.push(upgraded);
            }
            if showing && !self.is_visible() {
                return;
            }
            {
                let mut st = self.state.borrow_mut();
                if !showing {
                    st.reset();
                    st.offset = 0;
                }
                if st.offset >= icons.len() || st.capacity != capacity {
                    st.reset();
                    st.offset = 0;
                }
                if st.pending.as_ref().is_some_and(|(e, _, _)| {
                    !icons.iter().any(|i| {
                        (e.hwnd, e.owner_pid, e.guid, e.uid, e.callback_msg)
                            == (i.hwnd, i.owner_pid, i.guid, i.uid, i.callback_msg)
                    })
                }) {
                    st.pending = None;
                }
                st.capacity = capacity;
                st.logical = logical;
                st.physical = (w, h);
                st.anchor = Some((anchor_x, anchor_y, monitor));
                st.icons = Rc::new(icons);
                st.display_icons = display_icons;
                st.dark = dark;
            }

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
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                w,
                h,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            );
            if !showing {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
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

#[cfg(any(windows, test))]
pub(crate) fn axis(start: i32, span: i32, anchor: i32, desired: i32, center: bool) -> (i32, i32) {
    let span = span.max(1);
    let pad = if span > 16 { 8 } else { 0 };
    let size = desired.clamp(1, span - 2 * pad);
    let lo = start.saturating_add(pad);
    let hi = start.saturating_add(span - pad - size);
    (
        anchor
            .saturating_sub(if center { size / 2 } else { size })
            .clamp(lo, hi),
        size,
    )
}

#[cfg(any(windows, test))]
const COLS: i32 = 6;
#[cfg(any(windows, test))]
const CELL_SIZE: i32 = 32;
#[cfg(any(windows, test))]
const CELL_GAP: i32 = 2;
#[cfg(any(windows, test))]
const PAD: i32 = 6;
#[cfg(any(windows, test))]
const FOOTER_H: i32 = 20;
#[cfg(any(windows, test))]
fn scroll_page(offset: usize, step: usize, count: usize, delta: i16) -> usize {
    if delta > 0 {
        offset.saturating_sub(step)
    } else if delta < 0 && offset.saturating_add(step) < count {
        offset + step
    } else {
        offset
    }
}

#[test]
fn partial_last_page_stops_and_reverses() {
    assert_eq!(scroll_page(0, 12, 17, -120), 12);
    assert_eq!(scroll_page(12, 12, 17, -120), 12);
    assert_eq!(scroll_page(12, 12, 17, 120), 0);
    assert_eq!(scroll_page(0, 12, 12, -120), 0);
    assert_eq!(scroll_page(0, 12, 17, 0), 0);
}

#[cfg(any(windows, test))]
fn page_capacity(available: i32, scale: f32) -> usize {
    let rows = ((available as f32 / scale) as i32 - PAD * 2 - FOOTER_H + CELL_GAP)
        / (CELL_SIZE + CELL_GAP);
    rows.clamp(1, 40) as usize * COLS as usize
}

#[cfg(any(windows, test))]
const ICON_DRAW_SIZE: i32 = 18;

#[cfg(any(windows, test))]
fn drawer_dimensions(count: usize) -> (i32, i32) {
    if count == 0 {
        return (150, 52);
    }
    let count = count.min(512);
    let cols = (count as i32).min(COLS).max(2);
    let rows = ((count as i32) + COLS - 1) / COLS;
    let w = PAD * 2 + cols * CELL_SIZE + (cols - 1) * CELL_GAP;
    let h = PAD * 2 + rows * CELL_SIZE + (rows - 1) * CELL_GAP + FOOTER_H;
    (w.max(132), h)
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
#[derive(Clone, Default)]
struct DrawerState {
    acrylic: bool,
    pending: Option<(TrayIconEntry, i32, i32)>,
    anchor: Option<(i32, i32, MonitorRect)>,
    logical: (i32, i32),
    physical: (i32, i32),
    offset: usize,
    capacity: usize,
    icons: Rc<Vec<TrayIconEntry>>,
    display_icons: Vec<Option<Rc<dock_core::IconBitmap>>>,

    hovered: Option<usize>,
    dark: bool,
    tracking_leave: bool,
}

#[cfg(windows)]
impl DrawerState {
    fn reset(&mut self) {
        self.pending = None;
        self.hovered = None;
        self.tracking_leave = false;
    }
    fn page(&self) -> &[TrayIconEntry] {
        &self.icons
            [self.offset.min(self.icons.len())..(self.offset + self.capacity).min(self.icons.len())]
    }
    fn page_display_icon(&self, page_idx: usize) -> Option<&dock_core::IconBitmap> {
        let abs = self.offset.saturating_add(page_idx);
        self.display_icons
            .get(abs)
            .and_then(|o| o.as_deref())
            .or_else(|| self.icons.get(abs).and_then(|e| e.icon.as_ref()))
    }
    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        cell_at(self.logical, self.physical, self.page().len(), x, y)
    }
}

#[cfg(any(windows, test))]
fn cell_at(
    logical: (i32, i32),
    physical: (i32, i32),
    count: usize,
    x: i32,
    y: i32,
) -> Option<usize> {
    if x < 0 || y < 0 || x >= physical.0 || y >= physical.1 {
        return None;
    }
    let scale = fit_scale(logical, physical);
    let sc = |v: i32| (v as f32 * scale).round() as i32;
    let size = sc(CELL_SIZE).max(1);
    for idx in 0..count {
        let (cx, cy) = cell_origin(idx);
        let (cx, cy) = (sc(cx), sc(cy));
        if (cx..cx + size).contains(&x) && (cy..cy + size).contains(&y) {
            return Some(idx);
        }
    }
    None
}

#[test]
fn compact_pages_hit_only_occupied_cells() {
    let logical = drawer_dimensions(17);
    assert_eq!(logical, (214, 132));
    assert_eq!(page_capacity(131, 1.), 12);
    assert_eq!(cell_at((150, 52), (150, 52), 0, 10, 10), None);
    for scale in [1_f32, 1.25, 1.5, 2.] {
        let sc = |x: i32| (x as f32 * scale).round() as i32;
        let physical = (sc(214), sc(132));
        assert_eq!(page_capacity(physical.1, scale), 18);
        let hit = |x, y| cell_at(logical, physical, 17, sc(x), sc(y));
        assert_eq!(hit(6, 6), Some(0));
        assert_eq!(hit(38, 6), None);
        assert_eq!(hit(143, 75), Some(16));
        assert_eq!(hit(178, 75), None);
        assert_eq!(hit(10, 115), None);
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

#[cfg(any(windows, test))]
fn tray_draw_size(src: usize, target: usize, cell: usize, scale: f32) -> usize {
    if src == 0 || src > 20 || src >= target {
        return target;
    }
    let multiple = if src == 16 {
        if scale < 1.5 {
            1
        } else {
            2
        }
    } else {
        target / src
    };
    src * multiple.min(cell.saturating_sub(4) / src).max(1)
}

#[test]
fn tray_native_sizes_and_fractional_box_filter() {
    for (scale, expected) in [(1.0, 16), (1.25, 16), (1.5, 32), (2.0, 32)] {
        assert_eq!(
            tray_draw_size(
                16,
                (ICON_DRAW_SIZE as f32 * scale).round() as usize,
                (CELL_SIZE as f32 * scale).round() as usize,
                scale
            ),
            expected
        );
    }
    let bmp = dock_core::IconBitmap {
        width: 3,
        height: 1,
        premultiplied_bgra: vec![0, 0, 0, 255, 0, 0, 255, 255, 0, 0, 0, 255],
    };
    let mut dst = [0; 16];
    blit_premul_scaled(&mut dst, 2, 2, &bmp, 0, 0, 2);
    assert_eq!(dst.as_slice(), [0, 0, 85, 255].repeat(4));
}

/// Software-composites crisp rounded hover pills and high-DPI bilinear/area-filtered BGRA icons
/// natively at true physical pixels (`width × height`) so 4K/HiDPI displays are razor-sharp.
#[cfg(windows)]
fn paint_drawer_pixels(buf: &mut [u8], width: usize, height: usize, scale: f32, st: &DrawerState) {
    let sc = |v: i32| ((v as f32) * scale).round().max(1.0) as usize;
    let bg: [u8; 4] = if st.dark {
        [0x24, 0x1E, 0x1C, 0xFF]
    } else {
        [0xFA, 0xF6, 0xF5, 0xFF]
    };
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
        if st.acrylic {
            px[3] = 254;
        }
    }

    let footer_px = sc(FOOTER_H);
    let pad_px = sc(PAD);
    if !st.icons.is_empty() && height > footer_px + 2 {
        let div_y = height - footer_px;
        let div_px: [u8; 4] = if st.dark {
            [0x3E, 0x39, 0x37, 0xFF]
        } else {
            [0xE2, 0xDD, 0xDA, 0xFF]
        };
        for x in pad_px..width.saturating_sub(pad_px) {
            let off = (div_y * width + x) * 4;
            if off + 4 <= buf.len() {
                buf[off..off + 4].copy_from_slice(&div_px);
            }
        }
    }

    let cell_px = sc(CELL_SIZE);
    let icon_px = sc(ICON_DRAW_SIZE);
    let radius_px = sc(6);

    for (idx, _entry) in st.page().iter().enumerate() {
        let (cx, cy) = cell_origin(idx);
        let cx_px = ((cx as f32) * scale).round() as usize;
        let cy_px = ((cy as f32) * scale).round() as usize;
        if st.hovered == Some(idx) {
            let hover_bg: [u8; 4] = if st.dark {
                [0x42, 0x3B, 0x38, 0xFF]
            } else {
                [0xE8, 0xE3, 0xE0, 0xFF]
            };
            fill_rounded_rect(
                buf, width, height, cx_px, cy_px, cell_px, cell_px, radius_px, hover_bg,
            );
        }

        if let Some(bmp) = st.page_display_icon(idx) {
            let src_dim = bmp.width.max(bmp.height) as usize;
            let draw_dim = tray_draw_size(src_dim, icon_px, cell_px, scale);
            let ix = cx_px + cell_px.saturating_sub(draw_dim) / 2;
            let iy = cy_px + cell_px.saturating_sub(draw_dim) / 2;
            blit_premul_scaled(buf, width, height, bmp, ix, iy, draw_dim);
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

/// Smooth 2D bilinear/area-filtered premultiplied BGRA blitter (eliminates nearest-neighbor
/// pixelation on HiDPI / 4K displays).
#[cfg(any(windows, test))]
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
    if sw.checked_mul(sh).and_then(|n| n.checked_mul(4)) != Some(src.premultiplied_bgra.len())
        || sw == 0
        || sh == 0
        || dst_w.checked_mul(dst_h).and_then(|n| n.checked_mul(4)) != Some(dst.len())
        || dx >= dst_w
        || dy >= dst_h
        || target_dim == 0
    {
        return;
    }

    let src_px = &src.premultiplied_bgra;
    let sample_bilinear = |fx: f32, fy: f32| -> [u32; 4] {
        let cx = fx.clamp(0.0, (sw - 1) as f32);
        let cy = fy.clamp(0.0, (sh - 1) as f32);
        let x0 = (cx.floor() as usize).min(sw - 1);
        let y0 = (cy.floor() as usize).min(sh - 1);
        let x1 = (x0 + 1).min(sw - 1);
        let y1 = (y0 + 1).min(sh - 1);
        let tx = cx - x0 as f32;
        let ty = cy - y0 as f32;
        let w00 = (1.0 - tx) * (1.0 - ty);
        let w10 = tx * (1.0 - ty);
        let w01 = (1.0 - tx) * ty;
        let w11 = tx * ty;
        let i00 = (y0 * sw + x0) * 4;
        let i10 = (y0 * sw + x1) * 4;
        let i01 = (y1 * sw + x0) * 4;
        let i11 = (y1 * sw + x1) * 4;
        let mut out = [0u32; 4];
        for c in 0..4 {
            let v = src_px[i00 + c] as f32 * w00
                + src_px[i10 + c] as f32 * w10
                + src_px[i01 + c] as f32 * w01
                + src_px[i11 + c] as f32 * w11;
            out[c] = v.round().clamp(0.0, 255.0) as u32;
        }
        out
    };

    let scale_x = sw as f32 / target_dim as f32;
    let scale_y = sh as f32 / target_dim as f32;
    let exact_copy = sw == target_dim && sh == target_dim;
    let exact_int_upscale =
        target_dim > sw && target_dim > sh && target_dim % sw == 0 && target_dim % sh == 0;
    let area_downsampling = sw > target_dim || sh > target_dim;

    for py in 0..target_dim.min(dst_h - dy) {
        let ty = dy + py;
        if ty >= dst_h {
            continue;
        }
        let fy_center = (py as f32 + 0.5) * scale_y - 0.5;
        for px in 0..target_dim.min(dst_w - dx) {
            let tx = dx + px;
            if tx >= dst_w {
                continue;
            }
            let doff = (ty * dst_w + tx) * 4;
            if doff + 4 > dst.len() {
                continue;
            }
            let fx_center = (px as f32 + 0.5) * scale_x - 0.5;

            let [sb, sg, sr, sa] = if exact_copy || exact_int_upscale {
                let sx = (px * sw / target_dim).min(sw - 1);
                let sy = (py * sh / target_dim).min(sh - 1);
                let off = (sy * sw + sx) * 4;
                std::array::from_fn(|c| src_px[off + c] as u32)
            } else if area_downsampling {
                // Integrate the overlap of every source pixel with the destination footprint.
                let sy0 = py as f32 * scale_y;
                let sy1 = (py as f32 + 1.) * scale_y;
                let sx0 = px as f32 * scale_x;
                let sx1 = (px as f32 + 1.) * scale_x;
                let mut acc = [0f32; 4];
                let mut wsum = 0.;
                for sy in (sy0.floor() as usize).min(sh - 1)..(sy1.ceil() as usize).min(sh) {
                    let wy = ((sy as f32 + 1.).min(sy1) - (sy as f32).max(sy0)).max(0.);
                    for sx in (sx0.floor() as usize).min(sw - 1)..(sx1.ceil() as usize).min(sw) {
                        let wx = ((sx as f32 + 1.).min(sx1) - (sx as f32).max(sx0)).max(0.);
                        let w = wx * wy;
                        let off = (sy * sw + sx) * 4;
                        for c in 0..4 {
                            acc[c] += src_px[off + c] as f32 * w;
                        }
                        wsum += w;
                    }
                }
                if wsum > 0. {
                    acc.map(|v| (v / wsum).round().clamp(0., 255.) as u32)
                } else {
                    [0; 4]
                }
            } else {
                sample_bilinear(fx_center, fy_center)
            };
            let inv_a = 255 - sa;
            dst[doff] = (sb + (dst[doff] as u32 * inv_a) / 255).min(255) as u8;
            dst[doff + 1] = (sg + (dst[doff + 1] as u32 * inv_a) / 255).min(255) as u8;
            dst[doff + 2] = (sr + (dst[doff + 2] as u32 * inv_a) / 255).min(255) as u8;
            if sa != 0 {
                dst[doff + 3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supersampling_and_alpha_edges() {
        let bmp = dock_core::IconBitmap {
            width: 2,
            height: 2,
            premultiplied_bgra: vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 255],
        };
        let mut out = [0, 0, 0, 255];
        blit_premul_scaled(&mut out, 1, 1, &bmp, 0, 0, 1);
        assert_eq!(out, [0, 0, 64, 255]);
        blit_premul_scaled(&mut out, 1, 1, &bmp, usize::MAX, 0, usize::MAX);
        assert_eq!(out, [0, 0, 64, 255]);
        let mut pixels = [255, 100, 0, 254, 255, 100, 0, 255, 1, 2, 3, 0];
        repair_alpha(&mut pixels, 144);
        assert_eq!(pixels, [144, 56, 0, 144, 255, 100, 0, 255, 1, 2, 3, 255]);
    }

    #[test]
    fn hidpi_scale_respects_both_axes() {
        assert_eq!(fit_scale((100, 200), (150, 300)), 1.5);
        assert_eq!(fit_scale((100, 200), (200, 400)), 2.);
        assert_eq!(fit_scale((100, 200), (500, 1000)), 5.);
        assert_eq!(fit_scale((100, 200), (80, 100)), 0.5);
    }

    #[test]
    fn blit_rejects_bad_storage_and_clips() {
        let mut dst = [0u8; 16];
        let mut bmp = dock_core::IconBitmap {
            width: u32::MAX,
            height: u32::MAX,
            premultiplied_bgra: vec![255; 4],
        };
        blit_premul_scaled(&mut dst, 2, 2, &bmp, 1, 1, 24);
        assert_eq!(dst, [0; 16]);
        bmp.width = 1;
        bmp.height = 1;
        blit_premul_scaled(&mut dst, 2, 2, &bmp, 1, 1, 24);
        assert_eq!(dst[..12], [0; 12]);
        assert_eq!(dst[12..], [255; 4]);
    }

    #[test]
    fn tiny_and_negative_monitors() {
        assert_eq!(axis(-1920, 1920, -1, 200, true), (-208, 200));
        assert_eq!(axis(-10, 10, 0, 200, false), (-10, 10));
        assert_eq!(axis(i32::MAX, 1, 0, 10, true), (i32::MAX, 1));
        assert_eq!(drawer_dimensions(usize::MAX), drawer_dimensions(512));
    }

    #[test]
    fn tray_drawer_grid_layout_scales_cleanly() {
        assert_eq!(drawer_dimensions(0), (150, 52));
        let (w6, h6) = drawer_dimensions(6);
        let (w12, h12) = drawer_dimensions(12);
        assert_eq!(w6, w12);
        assert!(h12 > h6);
        assert_eq!(cell_origin(0), (PAD, PAD));
        assert_eq!(cell_origin(6), (PAD, PAD + CELL_SIZE + CELL_GAP));
    }
}
