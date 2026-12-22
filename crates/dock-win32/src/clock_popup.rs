//! Built-in 100% pure-Rust Windows 11 Calendar & Notification Center popup.
//!
//! Replaces Windows' native `Win+N` notification flyout with a zero-latency, Per-Monitor DPI
//! frosted Acrylic card anchored cleanly above the Dock's clock widget:
//! - Live digital clock (`HH:MM:SS`) + full Chinese date & weekday (`2026年12月22日 星期二`)
//! - Interactive monthly Gregorian calendar grid with `<` / `今天` / `>` navigation & today badge
//! - Live unread-app notification summary (click to focus the app) + quick notification actions

use crate::{MonitorRect, Win32Error};
#[cfg(windows)]
use std::{cell::RefCell, rc::Rc};

/// Lightweight unread notification summary row displayed inside the built-in clock popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationSummary {
    pub app_name: String,
    pub count: u32,
    pub hwnd: u64,
    pub process_id: u32,
}

/// Pure-Rust Gregorian calendar helper: returns whether `year` is a leap year.
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

/// Returns the number of days in `(year, month)` (`month` in `1..=12`).
pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Sakamoto's algorithm: returns weekday as `0 = Mon, 1 = Tue, ..., 6 = Sun` (Chinese calendar order).
pub fn monday_first_weekday(year: i32, month: u32, day: u32) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = i64::from(year) - i64::from(month < 3);
    let sun0 = (y + y.div_euclid(4) - y.div_euclid(100)
        + y.div_euclid(400)
        + i64::from(T[(month.clamp(1, 12) - 1) as usize])
        + i64::from(day))
    .rem_euclid(7) as usize;
    (sun0 + 6) % 7
}

/// Builds the 42-cell (6 rows × 7 cols, Monday-first) calendar matrix for `(year, month)`.
/// Each entry is `(day_number, is_current_month)`.
pub fn build_month_grid(year: i32, month: u32) -> [(u32, bool); 42] {
    let mut grid = [(1u32, false); 42];
    let first_wd = monday_first_weekday(year, month, 1);
    let cur_days = days_in_month(year, month);
    let prev_days = if month <= 1 {
        31
    } else {
        days_in_month(year, month - 1)
    };

    for (i, slot) in grid.iter_mut().enumerate() {
        if i < first_wd {
            let d = prev_days - (first_wd - 1 - i) as u32;
            *slot = (d, false);
        } else if i < first_wd + cur_days as usize {
            let d = (i - first_wd + 1) as u32;
            *slot = (d, true);
        } else {
            let d = (i - first_wd - cur_days as usize + 1) as u32;
            *slot = (d, false);
        }
    }
    grid
}

/// Shifts `(year, month)` by `delta` months (`-1` or `+1`), clamped safely to `1970..=2100`.
pub fn shift_month(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = i64::from(year) * 12 + i64::from(month.clamp(1, 12)) - 1 + i64::from(delta);
    let clamped = total.clamp(1970 * 12, 2100 * 12 + 11);
    (
        clamped.div_euclid(12) as i32,
        (clamped.rem_euclid(12) + 1) as u32,
    )
}

#[cfg(any(windows, test))]
fn chinese_weekday(sunday_zero: u8) -> &'static str {
    match sunday_zero % 7 {
        0 => "星期日",
        1 => "星期一",
        2 => "星期二",
        3 => "星期三",
        4 => "星期四",
        5 => "星期五",
        _ => "星期六",
    }
}

#[cfg(any(windows, test))]
const LOGICAL_W: i32 = 312;
#[cfg(any(windows, test))]
const LOGICAL_H_BASE: i32 = 368;

/// Built-in native Calendar & Notification Center popup window.
pub struct ClockCalendarPopup {
    #[cfg(windows)]
    hwnd: usize,
    #[cfg(windows)]
    state: Rc<RefCell<ClockPopupState>>,
    visible: bool,
}

impl ClockCalendarPopup {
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
                DeleteObject, DrawTextW, EndPaint, InvalidateRect, SelectObject, SetBkMode,
                SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
                DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS,
                DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HGDIOBJ, OUT_DEFAULT_PRECIS,
                PAINTSTRUCT, SRCCOPY, TRANSPARENT,
            };
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::System::SystemInformation::GetLocalTime;
            use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
                KillTimer, RegisterClassW, SetWindowLongPtrW, ShowWindow, CS_HREDRAW, CS_VREDRAW,
                GWLP_USERDATA, SW_HIDE, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_ERASEBKGND,
                WM_KEYDOWN, WM_LBUTTONUP, WM_NCDESTROY, WM_PAINT, WM_TIMER, WNDCLASSW,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            };

            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW clock popup: {e}")))?;
            let class_name = w!("Windows11DockClockPopup");

            unsafe extern "system" fn clock_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<ClockPopupState>;
                if !ptr.is_null() {
                    if msg == WM_NCDESTROY {
                        let _ = KillTimer(Some(hwnd), 1);
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        drop(Rc::from_raw(ptr));
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                    Rc::increment_strong_count(ptr);
                    let state = Rc::from_raw(ptr);
                    let hide = || {
                        let _ = KillTimer(Some(hwnd), 1);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    };

                    match msg {
                        WM_ERASEBKGND => return LRESULT(1),
                        WM_CLOSE => {
                            hide();
                            return LRESULT(0);
                        }
                        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
                            hide();
                            return LRESULT(0);
                        }
                        WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => {
                            hide();
                            return LRESULT(0);
                        }
                        WM_TIMER if wparam.0 == 1 => {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            return LRESULT(0);
                        }
                        WM_LBUTTONUP => {
                            let px = (lparam.0 & 0xFFFF) as i16 as i32;
                            let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                            let now = GetLocalTime();
                            let action = state.borrow_mut().handle_click(
                                px,
                                py,
                                (now.wYear as i32, now.wMonth as u32),
                            );
                            match action {
                                ClockClickAction::Repaint => {
                                    let _ = InvalidateRect(Some(hwnd), None, false);
                                }
                                ClockClickAction::FocusApp { hwnd: target, pid } => {
                                    hide();
                                    if crate::window_matches_process(target, pid) {
                                        let _ = crate::launch_or_activate("", Some(target));
                                    }
                                }
                                ClockClickAction::OpenNotificationSettings => {
                                    hide();
                                    let _ = crate::launch_or_activate(
                                        "ms-settings:notifications",
                                        None,
                                    );
                                }
                                ClockClickAction::OpenSystemNotifications => {
                                    hide();
                                    crate::sysinfo::open_notification_center();
                                }
                                ClockClickAction::None => {}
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
                                || st.logical.0 <= 0
                                || hdc.is_invalid()
                            {
                                let _ = EndPaint(hwnd, &ps);
                                return LRESULT(0);
                            }

                            let scale = crate::tray_popup::fit_scale(st.logical, (pw, ph));
                            let sc = |v: i32| ((v as f32) * scale).round() as i32;
                            let now = GetLocalTime();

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
                                        paint_clock_bg(
                                            pixels,
                                            pw as usize,
                                            ph as usize,
                                            scale,
                                            &st,
                                            now.wYear as i32,
                                            now.wMonth as u32,
                                            now.wDay as u32,
                                        );

                                        SetBkMode(mem_dc, TRANSPARENT);
                                        let fg_main = if st.dark {
                                            COLORREF(0x00F6F7FA)
                                        } else {
                                            COLORREF(0x001A1D24)
                                        };
                                        let fg_muted = if st.dark {
                                            COLORREF(0x00A6ABB6)
                                        } else {
                                            COLORREF(0x00666B75)
                                        };
                                        let fg_white = COLORREF(0x00FFFFFF);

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

                                        // 1. Live digital clock header
                                        let time_str = format!(
                                            "{:02}:{:02}:{:02}",
                                            now.wHour, now.wMinute, now.wSecond
                                        );
                                        draw_text(
                                            mem_dc,
                                            &time_str,
                                            RECT {
                                                left: sc(18),
                                                top: sc(12),
                                                right: pw - sc(18),
                                                bottom: sc(46),
                                            },
                                            26,
                                            600,
                                            fg_main,
                                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                                        );
                                        let date_str = format!(
                                            "{}年{}月{}日  {}",
                                            now.wYear,
                                            now.wMonth,
                                            now.wDay,
                                            chinese_weekday(now.wDayOfWeek as u8)
                                        );
                                        draw_text(
                                            mem_dc,
                                            &date_str,
                                            RECT {
                                                left: sc(18),
                                                top: sc(46),
                                                right: pw - sc(18),
                                                bottom: sc(66),
                                            },
                                            12,
                                            400,
                                            fg_muted,
                                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                                        );

                                        // 2. Month title & < 今天 > navigation
                                        let month_str =
                                            format!("{}年{}月", st.view_year, st.view_month);
                                        draw_text(
                                            mem_dc,
                                            &month_str,
                                            RECT {
                                                left: sc(18),
                                                top: sc(78),
                                                right: sc(170),
                                                bottom: sc(102),
                                            },
                                            14,
                                            600,
                                            fg_main,
                                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                                        );
                                        for (label, lx, rx) in
                                            [("‹", 196, 224), ("今天", 228, 268), ("›", 272, 298)]
                                        {
                                            draw_text(
                                                mem_dc,
                                                label,
                                                RECT {
                                                    left: sc(lx),
                                                    top: sc(78),
                                                    right: sc(rx),
                                                    bottom: sc(102),
                                                },
                                                12,
                                                500,
                                                fg_main,
                                                DT_CENTER
                                                    | DT_VCENTER
                                                    | DT_SINGLELINE
                                                    | DT_NOPREFIX,
                                            );
                                        }

                                        // 3. Weekday header
                                        let wds = ["一", "二", "三", "四", "五", "六", "日"];
                                        for (col, wd) in wds.iter().enumerate() {
                                            let x = 16 + col as i32 * 40;
                                            draw_text(
                                                mem_dc,
                                                wd,
                                                RECT {
                                                    left: sc(x),
                                                    top: sc(108),
                                                    right: sc(x + 40),
                                                    bottom: sc(128),
                                                },
                                                11,
                                                500,
                                                fg_muted,
                                                DT_CENTER
                                                    | DT_VCENTER
                                                    | DT_SINGLELINE
                                                    | DT_NOPREFIX,
                                            );
                                        }

                                        // 4. 6x7 day cells
                                        let grid = build_month_grid(st.view_year, st.view_month);
                                        for (idx, (day, in_month)) in grid.iter().enumerate() {
                                            let col = (idx % 7) as i32;
                                            let row = (idx / 7) as i32;
                                            let x = 16 + col * 40;
                                            let y = 132 + row * 28;
                                            let is_today = *in_month
                                                && st.view_year == now.wYear as i32
                                                && st.view_month == now.wMonth as u32
                                                && *day == now.wDay as u32;
                                            let color = if is_today {
                                                fg_white
                                            } else if *in_month {
                                                fg_main
                                            } else {
                                                fg_muted
                                            };
                                            draw_text(
                                                mem_dc,
                                                &day.to_string(),
                                                RECT {
                                                    left: sc(x),
                                                    top: sc(y),
                                                    right: sc(x + 40),
                                                    bottom: sc(y + 26),
                                                },
                                                12,
                                                if is_today { 600 } else { 400 },
                                                color,
                                                DT_CENTER
                                                    | DT_VCENTER
                                                    | DT_SINGLELINE
                                                    | DT_NOPREFIX,
                                            );
                                        }

                                        // 5. Notification summary + footer actions
                                        let notif_top = 308;
                                        if st.notifications.is_empty() {
                                            draw_text(
                                                mem_dc,
                                                "暂无新的未读应用消息",
                                                RECT {
                                                    left: sc(18),
                                                    top: sc(notif_top),
                                                    right: pw - sc(18),
                                                    bottom: sc(notif_top + 22),
                                                },
                                                11,
                                                400,
                                                fg_muted,
                                                DT_LEFT
                                                    | DT_VCENTER
                                                    | DT_SINGLELINE
                                                    | DT_NOPREFIX
                                                    | DT_END_ELLIPSIS,
                                            );
                                        } else {
                                            for (i, n) in
                                                st.notifications.iter().take(2).enumerate()
                                            {
                                                let row_y = notif_top + i as i32 * 22;
                                                let line = format!(
                                                    "● {} · {} 条未读",
                                                    n.app_name, n.count
                                                );
                                                draw_text(
                                                    mem_dc,
                                                    &line,
                                                    RECT {
                                                        left: sc(18),
                                                        top: sc(row_y),
                                                        right: pw - sc(18),
                                                        bottom: sc(row_y + 20),
                                                    },
                                                    11,
                                                    500,
                                                    fg_main,
                                                    DT_LEFT
                                                        | DT_VCENTER
                                                        | DT_SINGLELINE
                                                        | DT_NOPREFIX
                                                        | DT_END_ELLIPSIS,
                                                );
                                            }
                                        }

                                        let btn_y = st.logical.1 - 34;
                                        draw_text(
                                            mem_dc,
                                            "通知设置",
                                            RECT {
                                                left: sc(18),
                                                top: sc(btn_y),
                                                right: sc(150),
                                                bottom: sc(btn_y + 24),
                                            },
                                            11,
                                            500,
                                            fg_main,
                                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                                        );
                                        draw_text(
                                            mem_dc,
                                            "系统通知中心",
                                            RECT {
                                                left: sc(162),
                                                top: sc(btn_y),
                                                right: sc(294),
                                                bottom: sc(btn_y + 24),
                                            },
                                            11,
                                            500,
                                            fg_main,
                                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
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
                lpfnWndProc: Some(clock_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("Windows11DockClockPopup"),
                WS_POPUP,
                0,
                0,
                LOGICAL_W,
                LOGICAL_H_BASE,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW clock popup: {e}")))?;

            let state = Rc::new(RefCell::new(ClockPopupState::default()));
            let raw = Rc::into_raw(Rc::clone(&state));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != raw as isize {
                drop(Rc::from_raw(raw));
                let _ = DestroyWindow(hwnd);
                return Err(Win32Error::Api("failed to attach clock popup state".into()));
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
            use windows::Win32::UI::WindowsAndMessaging::{KillTimer, ShowWindow, SW_HIDE};
            let h = HWND(self.hwnd as *mut c_void);
            let _ = KillTimer(Some(h), 1);
            let _ = ShowWindow(h, SW_HIDE);
        }
        self.visible = false;
    }

    #[cfg(windows)]
    pub fn refresh(&mut self, notifications: Vec<NotificationSummary>) {
        if !self.is_visible() {
            return;
        }
        let mut st = self.state.borrow_mut();
        if st.notifications == notifications {
            return;
        }
        st.notifications = notifications;
        drop(st);
        unsafe {
            let hwnd = windows::Win32::Foundation::HWND(self.hwnd as *mut _);
            let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn toggle(
        &mut self,
        notifications: Vec<NotificationSummary>,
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
            use crate::tray_popup::{axis, fit_scale, monitor_scale};
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
            };
            use windows::Win32::Graphics::Gdi::InvalidateRect;
            use windows::Win32::System::SystemInformation::GetLocalTime;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, HWND_TOPMOST, SW_SHOW,
            };

            let hwnd = HWND(self.hwnd as *mut c_void);
            let now = GetLocalTime();
            // Reserve the second row so live badge changes never move a button under the cursor.
            let logical_h = LOGICAL_H_BASE + 22;
            let available = anchor_y
                .saturating_sub(monitor.top)
                .saturating_sub(22)
                .max(1);
            let scale = monitor_scale(anchor_x, anchor_y).min(fit_scale(
                (LOGICAL_W, logical_h),
                (monitor.width.saturating_sub(16).max(1), available),
            ));
            let (left, phys_w) = axis(
                monitor.left,
                monitor.width,
                anchor_x,
                (LOGICAL_W as f32 * scale).round() as i32,
                true,
            );
            let (top, phys_h) = axis(
                monitor.top,
                monitor.height,
                anchor_y.saturating_sub(14),
                (logical_h as f32 * scale).round() as i32,
                false,
            );

            {
                let mut st = self.state.borrow_mut();
                st.view_year = now.wYear as i32;
                st.view_month = now.wMonth as u32;
                st.dark = dark;
                st.notifications = notifications;
                st.logical = (LOGICAL_W, logical_h);
                st.physical = (phys_w, phys_h);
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

            if SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                phys_w,
                phys_h,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            )
            .is_err()
            {
                return;
            }
            if SetTimer(Some(hwnd), 1, 1000, None) == 0 {
                return;
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            if !self.is_visible() {
                self.hide();
                return;
            }
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }

        #[cfg(not(windows))]
        {
            let _ = (notifications, anchor_x, anchor_y, monitor, dark);
        }

        self.visible = true;
    }
}

impl Drop for ClockCalendarPopup {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow, KillTimer};
            if self.hwnd != 0 {
                let h = HWND(self.hwnd as *mut c_void);
                let _ = KillTimer(Some(h), 1);
                if IsWindow(Some(h)).as_bool() {
                    let _ = DestroyWindow(h);
                }
            }
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Default)]
struct ClockPopupState {
    view_year: i32,
    view_month: u32,
    #[cfg(windows)]
    dark: bool,
    #[cfg(windows)]
    acrylic: bool,
    notifications: Vec<NotificationSummary>,
    logical: (i32, i32),
    physical: (i32, i32),
}

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
enum ClockClickAction {
    None,
    Repaint,
    FocusApp { hwnd: u64, pid: u32 },
    OpenNotificationSettings,
    OpenSystemNotifications,
}

#[cfg(any(windows, test))]
impl ClockPopupState {
    fn handle_click(&mut self, x: i32, y: i32, today: (i32, u32)) -> ClockClickAction {
        use ClockClickAction::*;
        if !(0..self.physical.0).contains(&x) || !(0..self.physical.1).contains(&y) {
            return None;
        }
        let scale = crate::tray_popup::fit_scale(self.logical, self.physical);
        let sc = |v: i32| (v as f32 * scale).round() as i32;
        let hit = |l, r, t, b| (sc(l)..sc(r)).contains(&x) && (sc(t)..sc(b)).contains(&y);
        for (l, r, delta) in [(196, 224, -1), (228, 268, 0), (272, 298, 1)] {
            if hit(l, r, 78, 102) {
                (self.view_year, self.view_month) = if delta == 0 {
                    today
                } else {
                    shift_month(self.view_year, self.view_month, delta)
                };
                return Repaint;
            }
        }
        let top = self.logical.1 - 34;
        if hit(18, 150, top, top + 24) {
            return OpenNotificationSettings;
        }
        if hit(162, 294, top, top + 24) {
            return OpenSystemNotifications;
        }
        for (i, n) in self.notifications.iter().take(2).enumerate() {
            let y = 308 + i as i32 * 22;
            if hit(18, 294, y, y + 20) {
                return FocusApp {
                    hwnd: n.hwnd,
                    pid: n.process_id,
                };
            }
        }
        None
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn paint_clock_bg(
    buf: &mut [u8],
    bw: usize,
    bh: usize,
    scale: f32,
    st: &ClockPopupState,
    today_y: i32,
    today_m: u32,
    today_d: u32,
) {
    let sc = |v: i32| ((v as f32) * scale).round().max(0.0) as usize;
    let bg: [u8; 4] = if st.dark {
        [0x24, 0x1E, 0x1C, 0xFF]
    } else {
        [0xFA, 0xF6, 0xF5, 0xFF]
    };
    let div_px: [u8; 4] = if st.dark {
        [0x3E, 0x39, 0x37, 0xFF]
    } else {
        [0xE0, 0xDC, 0xD9, 0xFF]
    };
    let pill_bg: [u8; 4] = if st.dark {
        [0x36, 0x30, 0x2E, 0xFF]
    } else {
        [0xEA, 0xE6, 0xE3, 0xFF]
    };
    let accent_blue: [u8; 4] = [0xF6, 0x82, 0x3B, 0xFF]; // BGRA #3B82F6

    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
        if st.acrylic {
            px[3] = 254;
        }
    }

    // Horizontal dividers
    for div_logical_y in [71, 302] {
        let y = sc(div_logical_y);
        if y < bh {
            for x in sc(16)..bw.saturating_sub(sc(16)) {
                let off = (y * bw + x) * 4;
                if off + 4 <= buf.len() {
                    buf[off..off + 4].copy_from_slice(&div_px);
                }
            }
        }
    }

    // Month nav buttons subtle pills
    for (lx, rx) in [(196, 224), (228, 268), (272, 298)] {
        fill_rr(
            buf,
            bw,
            bh,
            sc(lx),
            sc(78),
            sc(rx - lx),
            sc(24),
            sc(6),
            pill_bg,
        );
    }

    // Highlight today cell in accent blue
    let grid = build_month_grid(st.view_year, st.view_month);
    for (idx, (day, in_month)) in grid.iter().enumerate() {
        if *in_month && st.view_year == today_y && st.view_month == today_m && *day == today_d {
            let col = (idx % 7) as i32;
            let row = (idx / 7) as i32;
            let x = 16 + col * 40 + 6;
            let y = 132 + row * 28;
            fill_rr(
                buf,
                bw,
                bh,
                sc(x),
                sc(y),
                sc(28),
                sc(26),
                sc(13),
                accent_blue,
            );
        }
    }

    // Footer action pills
    let btn_y = st.logical.1 - 34;
    fill_rr(
        buf,
        bw,
        bh,
        sc(18),
        sc(btn_y),
        sc(132),
        sc(24),
        sc(7),
        pill_bg,
    );
    fill_rr(
        buf,
        bw,
        bh,
        sc(162),
        sc(btn_y),
        sc(132),
        sc(24),
        sc(7),
        pill_bg,
    );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_boundaries_and_weekdays() {
        assert_eq!(chinese_weekday(0), "星期日");
        assert_eq!(chinese_weekday(6), "星期六");
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(2100));
        assert_eq!(shift_month(i32::MAX, 12, i32::MAX), (2100, 12));
        assert_eq!(shift_month(i32::MIN, 1, i32::MIN), (1970, 1));
        let mut weekday = 3; // Thursday, January 1 1970
        for year in 1970..=2100 {
            for month in 1..=12 {
                let grid = build_month_grid(year, month);
                let days = days_in_month(year, month) as usize;
                assert_eq!(
                    grid.iter().position(|&cell| cell == (1, true)),
                    Some(weekday)
                );
                assert_eq!(grid.iter().filter(|v| v.1).count(), days);
                weekday = (weekday + days) % 7;
            }
        }
    }

    #[test]
    fn calendar_clicks_match_scaled_buttons() {
        use ClockClickAction::*;
        let mut st = ClockPopupState {
            view_year: 1970,
            view_month: 1,
            logical: (LOGICAL_W, LOGICAL_H_BASE + 22),
            physical: (468, 585),
            notifications: vec![NotificationSummary {
                app_name: "Chat".into(),
                count: 2,
                hwnd: 25,
                process_id: 12,
            }],
            ..Default::default()
        };
        let now = (2026, 12);
        assert_eq!(st.handle_click(294, 117, now), Repaint);
        assert_eq!(st.view_year, 1970);
        assert_eq!(st.handle_click(336, 117, now), None);
        assert_eq!(st.handle_click(342, 117, now), Repaint);
        assert_eq!((st.view_year, st.view_month), now);
        assert_eq!(st.handle_click(408, 117, now), Repaint);
        assert_eq!((st.view_year, st.view_month), (2027, 1));
        assert_eq!(
            st.handle_click(27, 462, now),
            FocusApp { hwnd: 25, pid: 12 }
        );
        assert_eq!(st.handle_click(27, 492, now), None);
        assert_eq!(st.handle_click(27, 534, now), OpenNotificationSettings);
        assert_eq!(st.handle_click(243, 534, now), OpenSystemNotifications);
        assert_eq!(st.handle_click(-1, 534, now), None);
    }

    #[test]
    fn calendar_math_handles_leap_years_weekdays_and_month_rollover() {
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        // 2026-12-22 is Tuesday (Monday=0 -> Tuesday=1)
        assert_eq!(monday_first_weekday(2026, 12, 22), 1);
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));

        let grid = build_month_grid(2026, 12);
        // 2026-12-01 is Tuesday -> index 1 is (1, true), index 0 is Nov 30 (30, false)
        assert_eq!(grid[0], (30, false));
        assert_eq!(grid[1], (1, true));
        assert_eq!(grid[31], (31, true));
        assert_eq!(grid[32], (1, false));
    }
}
