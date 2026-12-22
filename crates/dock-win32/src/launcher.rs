//! Spotlight floating search, calculator clipboard and background local index.
#[cfg(windows)]
use dock_core::SearchResultKind;
use dock_core::{IndexedEntry, SearchCategory, SearchIndex, SearchResult};
use std::sync::mpsc::{self, Receiver};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherEvent {
    QueryChanged(String),
    CategoryChanged(SearchCategory),
    ExecuteSelected(usize),
    Dismissed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherKeyOutcome {
    PassThrough,
    Consumed,
    Event(LauncherEvent),
}
#[cfg(any(windows, test))]
const LOGICAL_W: i32 = 640;
const BAR_H: i32 = 58;
const ROW_H: i32 = 46;
const LIST_PAD_TOP: i32 = 8;
const LIST_PAD_BOT: i32 = 10;
const MAX_VISIBLE_ROWS: usize = 7;
pub fn spotlight_logical_height(result_count: usize) -> i32 {
    let rows = result_count.min(MAX_VISIBLE_ROWS) as i32;
    if rows == 0 {
        BAR_H
    } else {
        BAR_H + LIST_PAD_TOP + rows * ROW_H + LIST_PAD_BOT
    }
}
pub fn scan_spotlight_index() -> SearchIndex {
    use std::{
        collections::HashSet,
        path::{Path, PathBuf},
    };
    let mut apps = Vec::new();
    let mut files = Vec::new();
    let mut seen_apps = HashSet::new();
    fn walk_apps(
        dir: &Path,
        depth: usize,
        out: &mut Vec<IndexedEntry>,
        seen: &mut HashSet<String>,
        subtitle: &str,
    ) {
        if depth > 4 || out.len() >= 1200 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            if out.len() >= 1200 {
                break;
            }
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            #[cfg(windows)]
            if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
                continue;
            }
            if meta.is_symlink() {
                continue;
            }
            if meta.is_dir() {
                walk_apps(&path, depth + 1, out, seen, subtitle);
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !matches!(ext.as_str(), "lnk" | "appref-ms" | "url") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let name = stem.trim();
            let lower = name.to_lowercase();
            if name.is_empty()
                || ["uninstall", "卸载", "readme", "help"]
                    .iter()
                    .any(|s| lower.contains(s))
            {
                continue;
            }
            if seen.insert(lower) {
                out.push(IndexedEntry {
                    name: name.into(),
                    path: match path.to_str() {
                        Some(s) => s.to_owned(),
                        None => continue,
                    },
                    subtitle: subtitle.into(),
                    is_file: false,
                });
            }
        }
    }
    for (key, label) in [("ProgramData", "开始菜单"), ("APPDATA", "用户程序")] {
        if let Ok(root) = std::env::var(key) {
            walk_apps(
                &PathBuf::from(root).join(r"Microsoft\Windows\Start Menu\Programs"),
                0,
                &mut apps,
                &mut seen_apps,
                label,
            );
        }
    }
    if let Ok(up) = std::env::var("USERPROFILE") {
        let home = PathBuf::from(up);
        walk_apps(
            &home.join("Desktop"),
            0,
            &mut apps,
            &mut seen_apps,
            "桌面快捷方式",
        );
        for (dir, label) in [
            ("Desktop", "桌面"),
            ("Downloads", "下载"),
            ("Documents", "文档"),
        ] {
            let Ok(rd) = std::fs::read_dir(home.join(dir)) else {
                continue;
            };
            for entry in rd.flatten() {
                if files.len() >= 800 {
                    break;
                }
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if fname.starts_with('.')
                    || fname.eq_ignore_ascii_case("desktop.ini")
                    || matches!(ext.as_str(), "lnk" | "ini" | "tmp")
                {
                    continue;
                }
                files.push(IndexedEntry {
                    name: fname.into(),
                    path: match path.to_str() {
                        Some(s) => s.to_owned(),
                        None => continue,
                    },
                    subtitle: label.into(),
                    is_file: true,
                });
            }
        }
    }
    SearchIndex { apps, files }
}
pub fn copy_text_to_clipboard(owner: usize, text: &str) -> bool {
    #[cfg(not(windows))]
    {
        let _ = (owner, text);
        false
    }
    #[cfg(windows)]
    unsafe {
        use windows::Win32::{
            Foundation::{GlobalFree, HANDLE, HWND},
            System::{
                DataExchange::*,
                Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE},
                Ole::CF_UNICODETEXT,
            },
        };
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * 2;
        if owner == 0 || text.contains('\0') {
            return false;
        }
        let ok = if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let dst = GlobalLock(hmem);
            if !dst.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst.cast::<u16>(), wide.len());
                let _ = GlobalUnlock(hmem);
                if OpenClipboard(Some(HWND(owner as *mut _))).is_err() {
                    let _ = GlobalFree(Some(hmem));
                    return false;
                }
                let transferred = EmptyClipboard().is_ok()
                    && SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0))).is_ok();
                let _ = CloseClipboard();
                if transferred {
                    true
                } else {
                    let _ = GlobalFree(Some(hmem));
                    false
                }
            } else {
                let _ = GlobalFree(Some(hmem));
                false
            }
        } else {
            false
        };
        ok
    }
}
use crate::{MonitorRect, Win32Error};
#[cfg(windows)]
use std::{cell::RefCell, rc::Rc};
pub struct QuickSearchPopup {
    #[cfg(windows)]
    popup_hwnd: windows::Win32::Foundation::HWND,
    #[cfg(windows)]
    edit_hwnd: windows::Win32::Foundation::HWND,
    events: Receiver<LauncherEvent>,
    #[cfg(windows)]
    state: Rc<RefCell<SpotlightState>>,
    visible: bool,
}

impl QuickSearchPopup {
    pub fn new() -> Result<Self, Win32Error> {
        let (tx, rx) = mpsc::channel();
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
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW QuickSearchPopup: {e}")))?;
            let class_name = w!("Windows11DockSpotlight");

            unsafe extern "system" fn quicksearchpopup_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SpotlightState>;
                if !ptr.is_null() {
                    if msg == WM_NCDESTROY {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        let state = Rc::from_raw(ptr);
                        let mut st = state.borrow_mut();
                        for raw in [st.edit_font_raw, st.dark_brush_raw, st.light_brush_raw] {
                            if raw != 0 {
                                let _ = DeleteObject(HGDIOBJ(raw as *mut _));
                            }
                        }
                        st.edit_font_raw = 0;
                        st.dark_brush_raw = 0;
                        st.light_brush_raw = 0;
                        drop(st);
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                    Rc::increment_strong_count(ptr);
                    let state = Rc::from_raw(ptr);

                    let x = lparam.0 as i16 as i32;
                    let y = (lparam.0 >> 16) as i16 as i32;
                    match msg {
                        WM_ERASEBKGND => return LRESULT(1),
                        WM_MOUSEMOVE => {
                            let (nt, changed) = {
                                let mut st = state.borrow_mut();
                                let nt = !st.tracking_leave;
                                st.tracking_leave = true;
                                let row = st.hit_result_row(x, y);
                                let cat = st.hit_category_pill(x, y);
                                let ch = row != st.hovered_row || cat != st.hovered_cat;
                                st.hovered_row = row;
                                st.hovered_cat = cat;
                                if let Some(r) = row {
                                    st.selected = r;
                                }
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
                            st.hovered_row = None;
                            st.hovered_cat = None;
                            drop(st);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            return LRESULT(0);
                        }

                        WM_CTLCOLOREDIT => {
                            let dc = HDC(wparam.0 as *mut _);
                            let st = state.borrow();
                            if st.dark {
                                SetTextColor(dc, COLORREF(0x00F6F7FA));
                                SetBkColor(dc, COLORREF(0x00241E1C));
                                return LRESULT(st.dark_brush_raw as isize);
                            }
                            SetTextColor(dc, COLORREF(0x001A1D24));
                            SetBkColor(dc, COLORREF(0x00FAF6F5));
                            return LRESULT(st.light_brush_raw as isize);
                        }
                        WM_COMMAND
                            if wparam.0 & 65535 == 301
                                && ((wparam.0 >> 16) & 65535) as u32 == EN_CHANGE =>
                        {
                            let edit = HWND(state.borrow().edit_hwnd_raw as *mut _);
                            let len = GetWindowTextLengthW(edit).clamp(0, 4096);
                            let mut buf = vec![0u16; len as usize + 1];
                            let n = (GetWindowTextW(edit, &mut buf).max(0) as usize).min(buf.len());
                            let _ = state.borrow().tx.send(LauncherEvent::QueryChanged(
                                String::from_utf16_lossy(&buf[..n]),
                            ));
                            let _ = InvalidateRect(Some(hwnd), None, false);
                            return LRESULT(0);
                        }
                        WM_CLOSE | WM_ACTIVATE
                            if msg == WM_CLOSE || (wparam.0 & 65535) as u32 == WA_INACTIVE =>
                        {
                            let _ = state.borrow().tx.send(LauncherEvent::Dismissed);
                            return LRESULT(0);
                        }
                        WM_LBUTTONUP => {
                            let ev = {
                                let mut st = state.borrow_mut();
                                if let Some(cat) = st.hit_category_pill(x, y) {
                                    st.category = cat;
                                    Some(LauncherEvent::CategoryChanged(cat))
                                } else if let Some(row) = st.hit_result_row(x, y) {
                                    st.selected = row;
                                    Some(LauncherEvent::ExecuteSelected(row))
                                } else {
                                    None
                                }
                            };
                            if let Some(ev) = ev {
                                let _ = state.borrow().tx.send(ev);
                                let _ = InvalidateRect(Some(hwnd), None, false);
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
                                        paint_spotlight_bg(
                                            pixels,
                                            pw as usize,
                                            ph as usize,
                                            scale,
                                            &st,
                                        );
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
                                            COLORREF(0x009fa5b2)
                                        } else {
                                            COLORREF(0x00666b75)
                                        };
                                        let white = COLORREF(0xffffff);
                                        for (idx, cat) in SearchCategory::ALL.iter().enumerate() {
                                            let (l, r) = category_pill_x(idx);
                                            let active = st.category == *cat;
                                            text(
                                                cat.label(),
                                                l,
                                                14,
                                                r,
                                                44,
                                                12,
                                                if active { 600 } else { 500 },
                                                if active { white } else { muted },
                                                DT_CENTER,
                                            );
                                        }
                                        for (idx, res) in
                                            st.results.iter().take(MAX_VISIBLE_ROWS).enumerate()
                                        {
                                            let top = BAR_H + LIST_PAD_TOP + idx as i32 * ROW_H;
                                            let sel = st.selected == idx;
                                            let badge = match res.kind {
                                                SearchResultKind::RunningWindow { .. } => "窗",
                                                SearchResultKind::PinnedApp { .. }
                                                | SearchResultKind::InstalledApp { .. } => "应",
                                                SearchResultKind::LocalFile { .. } => "文",
                                                SearchResultKind::CalculatorResult { .. } => "=",
                                                SearchResultKind::SystemCommand { .. } => "命",
                                            };
                                            let col = if sel { white } else { fg };
                                            text(
                                                badge,
                                                20,
                                                top + 7,
                                                48,
                                                top + 35,
                                                12,
                                                700,
                                                col,
                                                DT_CENTER,
                                            );
                                            text(
                                                &res.title,
                                                58,
                                                top + 4,
                                                618,
                                                top + 25,
                                                13,
                                                600,
                                                col,
                                                DT_LEFT,
                                            );
                                            text(
                                                &res.subtitle,
                                                58,
                                                top + 24,
                                                618,
                                                top + 42,
                                                11,
                                                400,
                                                if sel { COLORREF(0x00e4ecff) } else { muted },
                                                DT_LEFT,
                                            );
                                        }
                                        if st.acrylic
                                            && windows::Win32::Graphics::Gdi::GdiFlush().as_bool()
                                        {
                                            let data = std::slice::from_raw_parts_mut(
                                                bits.cast::<u8>(),
                                                (pw as usize) * (ph as usize) * 4,
                                            );
                                            crate::tray_popup::repair_alpha(data, 182);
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
                lpfnWndProc: Some(quicksearchpopup_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("Windows11DockSpotlight"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                LOGICAL_W,
                BAR_H,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW QuickSearchPopup: {e}")))?;

            let edit_hwnd = CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                48,
                16,
                348,
                28,
                Some(hwnd),
                Some(HMENU(301 as *mut _)),
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| {
                let _ = DestroyWindow(hwnd);
                Win32Error::Api(format!("Spotlight edit: {e}"))
            })?;
            let _ = SendMessageW(
                edit_hwnd,
                0x1501,
                Some(WPARAM(1)),
                Some(LPARAM(w!("聚焦搜索").as_ptr() as isize)),
            );
            let dark = CreateSolidBrush(COLORREF(0x00241E1C));
            let light = CreateSolidBrush(COLORREF(0x00faf6f5));
            let state = Rc::new(RefCell::new(SpotlightState {
                tx,
                edit_hwnd_raw: edit_hwnd.0 as usize,
                dark_brush_raw: dark.0 as usize,
                light_brush_raw: light.0 as usize,
                ..Default::default()
            }));
            let raw = Rc::into_raw(Rc::clone(&state));
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != raw as isize {
                drop(Rc::from_raw(raw));
                let _ = DeleteObject(HGDIOBJ(dark.0));
                let _ = DeleteObject(HGDIOBJ(light.0));
                let _ = DestroyWindow(hwnd);
                return Err(Win32Error::Api(
                    "failed to attach QuickSearchPopup state".into(),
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
                popup_hwnd: hwnd,
                edit_hwnd,
                state,
                visible: false,
                events: rx,
            })
        }
        #[cfg(not(windows))]
        {
            let _ = tx;
            Ok(Self {
                visible: false,
                events: rx,
            })
        }
    }
    pub fn is_visible(&self) -> bool {
        self.visible
    }
    pub fn category(&self) -> SearchCategory {
        #[cfg(windows)]
        {
            self.state.borrow().category
        }
        #[cfg(not(windows))]
        {
            SearchCategory::All
        }
    }
    pub fn show(&mut self, monitor: MonitorRect, dark: bool) {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::{
                core::w,
                Win32::{
                    Foundation::{LPARAM, WPARAM},
                    Graphics::{Dwm::*, Gdi::*},
                    UI::{Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
                },
            };

            let _ = self.poll_events();
            let hwnd = self.popup_hwnd;
            let scale = crate::tray_popup::monitor_scale(
                monitor.left.saturating_add(monitor.width / 2),
                monitor.top.saturating_add(monitor.height / 4),
            )
            .min(crate::tray_popup::fit_scale(
                (LOGICAL_W, spotlight_logical_height(MAX_VISIBLE_ROWS)),
                (
                    monitor.width.saturating_sub(24).max(1),
                    monitor.height.saturating_sub(32).max(1),
                ),
            ));
            let sc = |v: i32| (v as f32 * scale).round() as i32;
            {
                let mut st = self.state.borrow_mut();
                st.monitor = monitor;
                st.dark = dark;
                st.scale = scale;
                st.selected = 0;
                st.hovered_row = None;
                st.hovered_cat = None;
                st.category = SearchCategory::All;
                st.tracking_leave = false;
                drop(st);
                let new_font = CreateFontW(
                    -sc(18).max(14),
                    0,
                    0,
                    0,
                    400,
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
                let _ = SendMessageW(
                    self.edit_hwnd,
                    WM_SETFONT,
                    Some(WPARAM(new_font.0 as usize)),
                    Some(LPARAM(1)),
                );
                let mut st = self.state.borrow_mut();
                if st.edit_font_raw != 0 {
                    let _ = DeleteObject(HGDIOBJ(st.edit_font_raw as *mut _));
                }
                st.edit_font_raw = new_font.0 as usize;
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

            let _ = SendMessageW(self.edit_hwnd, 0xc5, Some(WPARAM(4096)), None);
            let _ = SetWindowTextW(self.edit_hwnd, w!(""));
            let _ = MoveWindow(self.edit_hwnd, sc(48), sc(16), sc(348), sc(28), true);
            let logical_h = spotlight_logical_height(self.state.borrow().results.len());
            let pw = sc(LOGICAL_W).min(monitor.width.saturating_sub(24).max(200));
            let ph = sc(logical_h).min(monitor.height.saturating_sub(32).max(sc(BAR_H)));
            let x = monitor
                .left
                .saturating_add(monitor.width.saturating_sub(pw) / 2);
            let y = monitor.top.saturating_add(
                (monitor.height / 5)
                    .min(
                        monitor
                            .height
                            .saturating_sub(sc(spotlight_logical_height(MAX_VISIBLE_ROWS)) + 16),
                    )
                    .max(0),
            );
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, pw, ph, SWP_SHOWWINDOW);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(self.edit_hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        #[cfg(not(windows))]
        let _ = (monitor, dark);
        self.visible = true;
    }
    pub fn hide(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::*;
            let _ = ShowWindow(self.popup_hwnd, SW_HIDE);
        }
        self.visible = false;
    }
    pub fn set_results(&self, results: &[SearchResult]) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::{Graphics::Gdi::InvalidateRect, UI::WindowsAndMessaging::*};
            let (pw, ph) = {
                let mut st = self.state.borrow_mut();
                st.results = results.iter().take(MAX_VISIBLE_ROWS).cloned().collect();
                st.hovered_row = None;
                st.selected = 0;
                let scale = st.scale;
                let logical_h = spotlight_logical_height(st.results.len());
                (
                    ((LOGICAL_W as f32 * scale).round() as i32)
                        .min(st.monitor.width.saturating_sub(24).max(200)),
                    ((logical_h as f32 * scale).round() as i32)
                        .min(st.monitor.height.saturating_sub(32).max(58)),
                )
            };
            if self.visible {
                let _ = SetWindowPos(
                    self.popup_hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    pw,
                    ph,
                    SWP_NOMOVE | SWP_NOACTIVATE,
                );
                let _ = InvalidateRect(Some(self.popup_hwnd), None, false);
            }
        }
        #[cfg(not(windows))]
        let _ = results;
    }
    pub fn poll_events(&self) -> Vec<LauncherEvent> {
        self.events.try_iter().collect()
    }
    #[cfg(windows)]
    pub fn handle_key_message(
        &mut self,
        msg_hwnd: windows::Win32::Foundation::HWND,
        msg: u32,
        wparam: windows::Win32::Foundation::WPARAM,
    ) -> LauncherKeyOutcome {
        use windows::Win32::{
            Graphics::Gdi::InvalidateRect,
            UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::WM_KEYDOWN},
        };
        if !self.visible
            || msg != WM_KEYDOWN
            || (msg_hwnd != self.popup_hwnd && msg_hwnd != self.edit_hwnd)
        {
            return LauncherKeyOutcome::PassThrough;
        }
        // Let the native edit control handle candidate selection during IME composition.
        unsafe {
            use windows::Win32::UI::Input::Ime::*;
            let context = ImmGetContext(self.edit_hwnd);
            if !context.0.is_null() {
                let composing = ImmGetCompositionStringW(context, GCS_COMPSTR, None, 0) > 0;
                let _ = ImmReleaseContext(self.edit_hwnd, context);
                if composing {
                    return LauncherKeyOutcome::PassThrough;
                }
            }
        }
        let vk = wparam.0 as u16;
        if vk == VK_ESCAPE.0 {
            return LauncherKeyOutcome::Event(LauncherEvent::Dismissed);
        }
        if vk == VK_TAB.0 {
            let next = {
                let mut st = self.state.borrow_mut();
                st.category = st.category.next();
                st.selected = 0;
                st.category
            };
            unsafe {
                let _ = InvalidateRect(Some(self.popup_hwnd), None, false);
            }
            return LauncherKeyOutcome::Event(LauncherEvent::CategoryChanged(next));
        }
        if vk == VK_RETURN.0 {
            let st = self.state.borrow();
            if st.selected < st.results.len() {
                return LauncherKeyOutcome::Event(LauncherEvent::ExecuteSelected(st.selected));
            }
            return LauncherKeyOutcome::Consumed;
        }
        if vk == VK_DOWN.0 || vk == VK_UP.0 {
            let mut st = self.state.borrow_mut();
            let n = st.results.len();
            if n > 0 {
                st.selected = (st.selected + if vk == VK_DOWN.0 { 1 } else { n - 1 }) % n;
                drop(st);
                unsafe {
                    let _ = InvalidateRect(Some(self.popup_hwnd), None, false);
                }
            }
            return LauncherKeyOutcome::Consumed;
        }
        LauncherKeyOutcome::PassThrough
    }
}
impl Drop for QuickSearchPopup {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::*;
            if IsWindow(Some(self.popup_hwnd)).as_bool() {
                let _ = DestroyWindow(self.popup_hwnd);
            }
        }
    }
}
#[cfg(any(windows, test))]
fn category_pill_x(idx: usize) -> (i32, i32) {
    let start = 408 + idx as i32 * 55;
    (start, start + 50)
}
#[cfg(windows)]
#[derive(Clone)]
struct SpotlightState {
    tx: mpsc::Sender<LauncherEvent>,
    edit_hwnd_raw: usize,
    edit_font_raw: usize,
    dark_brush_raw: usize,
    light_brush_raw: usize,
    monitor: MonitorRect,
    dark: bool,
    acrylic: bool,
    scale: f32,
    category: SearchCategory,
    results: Vec<SearchResult>,
    selected: usize,
    hovered_row: Option<usize>,
    hovered_cat: Option<SearchCategory>,
    tracking_leave: bool,
}
#[cfg(windows)]
impl Default for SpotlightState {
    fn default() -> Self {
        let (tx, _) = mpsc::channel();
        Self {
            tx,
            edit_hwnd_raw: 0,
            edit_font_raw: 0,
            dark_brush_raw: 0,
            light_brush_raw: 0,
            monitor: MonitorRect {
                left: 0,
                top: 0,
                width: LOGICAL_W,
                height: BAR_H,
            },
            dark: true,
            acrylic: false,
            scale: 1.,
            category: SearchCategory::All,
            results: Vec::new(),
            selected: 0,
            hovered_row: None,
            hovered_cat: None,
            tracking_leave: false,
        }
    }
}
#[cfg(windows)]
impl SpotlightState {
    fn hit_category_pill(&self, px: i32, py: i32) -> Option<SearchCategory> {
        let sc = |v: i32| (v as f32 * self.scale).round() as i32;
        if !(sc(14)..sc(14) + sc(30)).contains(&py) {
            return None;
        }
        SearchCategory::ALL
            .into_iter()
            .enumerate()
            .find_map(|(idx, cat)| {
                let (l, r) = category_pill_x(idx);
                (sc(l)..sc(l) + sc(r - l)).contains(&px).then_some(cat)
            })
    }
    fn hit_result_row(&self, px: i32, py: i32) -> Option<usize> {
        let sc = |v: i32| (v as f32 * self.scale).round() as i32;
        if !(sc(10)..sc(10) + sc(LOGICAL_W) - sc(20)).contains(&px) {
            return None;
        }
        (0..self.results.len().min(MAX_VISIBLE_ROWS)).find(|&idx| {
            let top = sc(BAR_H + LIST_PAD_TOP + idx as i32 * ROW_H);
            (top..top + sc(ROW_H - 4)).contains(&py)
        })
    }
}
#[cfg(windows)]
fn paint_spotlight_bg(buf: &mut [u8], bw: usize, bh: usize, scale: f32, st: &SpotlightState) {
    let sc = |v: i32| (v as f32 * scale).round() as usize;
    let bg = if st.dark {
        [36, 30, 28, 255]
    } else {
        [250, 246, 245, 255]
    };
    let div_px = if st.dark {
        [62, 57, 55, 255]
    } else {
        [226, 222, 219, 255]
    };
    let idle = if st.dark {
        [54, 48, 46, 255]
    } else {
        [236, 232, 229, 255]
    };
    let hover = if st.dark {
        [70, 63, 60, 255]
    } else {
        [223, 219, 216, 255]
    };
    let blue = [246, 130, 59, 255];
    let badge = if st.dark {
        [58, 52, 49, 255]
    } else {
        [232, 228, 225, 255]
    };
    let glass = if st.dark {
        [178, 184, 196, 255]
    } else {
        [94, 100, 112, 255]
    };
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }
    for y in sc(16)..sc(42).min(bh) {
        for x in sc(16)..sc(42).min(bw) {
            let dx = x as f32 - sc(27) as f32;
            let dy = y as f32 - sc(27) as f32;
            let dist = (dx * dx + dy * dy).sqrt();
            if (5.6 * scale..=7.5 * scale).contains(&dist)
                || (dx >= 4.2 * scale
                    && dy >= 4.2 * scale
                    && dx <= 10.5 * scale
                    && dy <= 10.5 * scale
                    && (dx - dy).abs() <= 1.3 * scale)
            {
                let off = (y * bw + x) * 4;
                buf[off..off + 4].copy_from_slice(&glass);
            }
        }
    }
    for (i, cat) in SearchCategory::ALL.iter().enumerate() {
        let (l, r) = category_pill_x(i);
        fill_rr(
            buf,
            bw,
            bh,
            sc(l),
            sc(14),
            sc(r - l),
            sc(30),
            sc(15),
            if st.category == *cat {
                blue
            } else if st.hovered_cat == Some(*cat) {
                hover
            } else {
                idle
            },
        );
    }
    if !st.results.is_empty() {
        let dy = sc(BAR_H);
        if dy < bh {
            for x in sc(14)..bw.saturating_sub(sc(14)) {
                let off = (dy * bw + x) * 4;
                buf[off..off + 4].copy_from_slice(&div_px);
            }
        }
        for idx in 0..st.results.len().min(MAX_VISIBLE_ROWS) {
            let top = BAR_H + LIST_PAD_TOP + idx as i32 * ROW_H;
            let sel = st.selected == idx;
            if sel || st.hovered_row == Some(idx) {
                fill_rr(
                    buf,
                    bw,
                    bh,
                    sc(10),
                    sc(top),
                    bw.saturating_sub(sc(20)),
                    sc(ROW_H - 4),
                    sc(10),
                    if sel { blue } else { idle },
                );
            }
            fill_rr(
                buf,
                bw,
                bh,
                sc(20),
                sc(top + 7),
                sc(28),
                sc(28),
                sc(8),
                if sel { [224, 107, 37, 255] } else { badge },
            );
        }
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

#[test]
fn spotlight_height_scales_cleanly_with_results() {
    assert_eq!(spotlight_logical_height(0), BAR_H);
    assert!(spotlight_logical_height(3) > BAR_H);
    assert_eq!(
        spotlight_logical_height(20),
        spotlight_logical_height(MAX_VISIBLE_ROWS)
    );
    let (l0, r0) = category_pill_x(0);
    let (l3, r3) = category_pill_x(3);
    assert!(l0 > 400 && r0 > l0 && l3 > r0 && r3 < LOGICAL_W);
}
