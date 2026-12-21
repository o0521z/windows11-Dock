//! Native `Alt+Space` floating Quick Search launcher popup (pre-created hidden for 0ms open).

use crate::{MonitorRect, Win32Error};
use dock_core::SearchResult;
use std::sync::mpsc::{self, Receiver};

/// Events emitted by the native Quick Search window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherEvent {
    QueryChanged(String),
    ExecuteSelected(usize),
    Dismissed,
}

/// Result of inspecting a Win32 key message targeted at the Quick Search popup or its child controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherKeyOutcome {
    PassThrough,
    Consumed,
    Event(LauncherEvent),
}

/// Pre-created native Win32 search popup with rounded Windows 11 corners, search input,
/// and result listbox driven by `dock_core::search::search_dock`.
pub struct QuickSearchPopup {
    #[cfg(windows)]
    popup_hwnd: windows::Win32::Foundation::HWND,
    #[cfg(windows)]
    edit_hwnd: windows::Win32::Foundation::HWND,
    #[cfg(windows)]
    list_hwnd: windows::Win32::Foundation::HWND,
    visible: bool,
    events: Receiver<LauncherEvent>,
}

impl QuickSearchPopup {
    pub fn new() -> Result<Self, Win32Error> {
        let (tx, rx) = mpsc::channel();

        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use std::sync::mpsc::Sender;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
            use windows::Win32::Graphics::Dwm::{
                DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            };
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, GetWindowTextLengthW,
                GetWindowTextW, RegisterClassW, SendMessageW, SetWindowLongPtrW, CS_HREDRAW,
                CS_VREDRAW, EN_CHANGE, ES_AUTOHSCROLL, GWLP_USERDATA, HMENU, LBN_DBLCLK,
                LBS_NOTIFY, LB_GETCURSEL, WA_INACTIVE, WM_ACTIVATE, WM_COMMAND,
                WM_CLOSE, WM_DESTROY, WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
            };

            const ID_EDIT: isize = 301;
            const ID_LIST: isize = 302;

            struct LauncherUserState {
                tx: Sender<LauncherEvent>,
                edit_hwnd: HWND,
                list_hwnd: HWND,
            }

            unsafe extern "system" fn launcher_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut LauncherUserState;
                if !ptr.is_null() {
                    let st = &*ptr;
                    match msg {
                        WM_COMMAND => {
                            let id = (wparam.0 & 0xFFFF) as isize;
                            let notif = ((wparam.0 >> 16) & 0xFFFF) as u32;
                            if id == ID_EDIT && notif == EN_CHANGE {
                                let len = GetWindowTextLengthW(st.edit_hwnd).min(32_767);
                                let query = if len > 0 {
                                    let mut buf = vec![0u16; (len as usize).saturating_add(1)];
                                    let copied = (GetWindowTextW(st.edit_hwnd, &mut buf).max(0)
                                        as usize)
                                        .min(buf.len());
                                    String::from_utf16_lossy(&buf[..copied])
                                } else {
                                    String::new()
                                };
                                let _ = st.tx.send(LauncherEvent::QueryChanged(query));
                                return LRESULT(0);
                            } else if id == ID_LIST && notif == LBN_DBLCLK {
                                let sel = SendMessageW(
                                    st.list_hwnd,
                                    LB_GETCURSEL,
                                    Some(WPARAM(0)),
                                    Some(LPARAM(0)),
                                )
                                .0;
                                if sel >= 0 {
                                    let _ =
                                        st.tx.send(LauncherEvent::ExecuteSelected(sel as usize));
                                }
                                return LRESULT(0);
                            }
                        }
                        WM_ACTIVATE => {
                            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                                let _ = st.tx.send(LauncherEvent::Dismissed);
                            }
                        }
                        WM_CLOSE => {
                            let _ = st.tx.send(LauncherEvent::Dismissed);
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

            let module = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| Win32Error::Api(format!("GetModuleHandleW: {e}")))?;
            let class_name = w!("Windows11DockQuickSearch");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(launcher_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let popup_w = 520;
            let popup_h = 310;
            let popup_hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("Windows11 Dock Search"),
                WS_POPUP | WS_BORDER,
                0,
                0,
                popup_w,
                popup_h,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW launcher: {e}")))?;

            // Own the parent immediately so child creation errors destroy the entire tree.
            let mut popup = Self {
                popup_hwnd,
                edit_hwnd: HWND::default(),
                list_hwnd: HWND::default(),
                visible: false,
                events: rx,
            };
            let edit_hwnd = CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_BORDER | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                14,
                14,
                popup_w - 28,
                34,
                Some(popup_hwnd),
                Some(HMENU(ID_EDIT as *mut c_void)),
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW edit: {e}")))?;

            let list_hwnd = CreateWindowExW(
                Default::default(),
                w!("LISTBOX"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_BORDER | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(LBS_NOTIFY as u32),
                14,
                58,
                popup_w - 28,
                popup_h - 72,
                Some(popup_hwnd),
                Some(HMENU(ID_LIST as *mut c_void)),
                Some(HINSTANCE(module.0)),
                None,
            )
            .map_err(|e| Win32Error::Api(format!("CreateWindowExW listbox: {e}")))?;

            let user_state = Box::new(LauncherUserState {
                tx,
                edit_hwnd,
                list_hwnd,
            });
            let ptr = Box::into_raw(user_state);
            SetWindowLongPtrW(popup_hwnd, GWLP_USERDATA, ptr as isize);
            if GetWindowLongPtrW(popup_hwnd, GWLP_USERDATA) != ptr as isize {
                drop(Box::from_raw(ptr));
                return Err(Win32Error::Api("launcher state installation failed".into()));
            }

            let corner = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                popup_hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const c_void,
                std::mem::size_of_val(&corner) as u32,
            );

            popup.edit_hwnd = edit_hwnd;
            popup.list_hwnd = list_hwnd;
            Ok(popup)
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

    /// Shows the search popup centered on the active monitor and focuses the query box.
    pub fn show(&mut self, monitor: MonitorRect) {
        #[cfg(windows)]
        unsafe {
            use windows::core::w;
            use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetForegroundWindow, SetWindowPos, SetWindowTextW, ShowWindow, HWND_TOPMOST,
                SWP_SHOWWINDOW, SW_SHOW,
            };

            let w = 520;
            let h = 310;
            let x = monitor.left + (monitor.width - w) / 2;
            let y = monitor.top + (monitor.height - h) / 3;
            let _ = SetWindowTextW(self.edit_hwnd, w!(""));
            let _ = SetWindowPos(self.popup_hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
            let _ = ShowWindow(self.popup_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.popup_hwnd);
            let _ = SetFocus(Some(self.edit_hwnd));
        }

        #[cfg(not(windows))]
        {
            let _ = monitor;
        }
        self.visible = true;
    }

    pub fn hide(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
            let _ = ShowWindow(self.popup_hwnd, SW_HIDE);
        }
        self.visible = false;
    }

    /// Updates the displayed search results in the native listbox.
    pub fn set_results(&self, results: &[SearchResult]) {
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::{LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{
                SendMessageW, LB_ADDSTRING, LB_RESETCONTENT, LB_SETCURSEL,
            };

            let _ = SendMessageW(
                self.list_hwnd,
                LB_RESETCONTENT,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            );
            for (index, res) in results.iter().enumerate() {
                let line = format!("{}  —  {}", res.title, res.subtitle);
                let wide: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
                let inserted = SendMessageW(
                    self.list_hwnd,
                    LB_ADDSTRING,
                    Some(WPARAM(0)),
                    Some(LPARAM(wide.as_ptr() as isize)),
                );
                if inserted.0 != index as isize {
                    // Never execute a different result than the visible selection.
                    let _ = SendMessageW(self.list_hwnd, LB_RESETCONTENT, None, None);
                    return;
                }
            }
            if !results.is_empty() {
                let _ = SendMessageW(
                    self.list_hwnd,
                    LB_SETCURSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(0)),
                );
            }
        }

        #[cfg(not(windows))]
        {
            let _ = results;
        }
    }

    pub fn poll_events(&self) -> Vec<LauncherEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.events.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Intercepts `Enter`, `Escape`, and `Up`/`Down` arrow keys targeted at the focused
    /// `EDIT` or `LISTBOX` child controls before `TranslateMessage`/`DispatchMessageW`.
    #[cfg(windows)]
    pub fn handle_key_message(
        &mut self,
        msg_hwnd: windows::Win32::Foundation::HWND,
        msg: u32,
        wparam: windows::Win32::Foundation::WPARAM,
    ) -> LauncherKeyOutcome {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP};
        use windows::Win32::UI::WindowsAndMessaging::{
            SendMessageW, LB_GETCURSEL, LB_SETCURSEL, WM_KEYDOWN,
        };

        if !self.visible || msg != WM_KEYDOWN {
            return LauncherKeyOutcome::PassThrough;
        }
        if msg_hwnd != self.popup_hwnd && msg_hwnd != self.edit_hwnd && msg_hwnd != self.list_hwnd {
            return LauncherKeyOutcome::PassThrough;
        }

        let vk = wparam.0 as u16;
        if vk == VK_ESCAPE.0 {
            return LauncherKeyOutcome::Event(LauncherEvent::Dismissed);
        }
        if vk == VK_RETURN.0 {
            let sel = unsafe {
                SendMessageW(self.list_hwnd, LB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)))
                    .0
            };
            return match usize::try_from(sel) {
                Ok(index) => LauncherKeyOutcome::Event(LauncherEvent::ExecuteSelected(index)),
                Err(_) => LauncherKeyOutcome::Consumed,
            };
        }
        if vk == VK_DOWN.0 || vk == VK_UP.0 {
            unsafe {
                let cur = SendMessageW(
                    self.list_hwnd,
                    LB_GETCURSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(0)),
                )
                .0;
                let count = SendMessageW(
                    self.list_hwnd,
                    windows::Win32::UI::WindowsAndMessaging::LB_GETCOUNT,
                    None,
                    None,
                ).0;
                if count <= 0 {
                    return LauncherKeyOutcome::Consumed;
                }
                let delta = if vk == VK_DOWN.0 { 1 } else { -1 };
                let next = cur.saturating_add(delta).clamp(0, count - 1);
                let _ = SendMessageW(
                    self.list_hwnd,
                    LB_SETCURSEL,
                    Some(WPARAM(next as usize)),
                    Some(LPARAM(0)),
                );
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
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow};
            if IsWindow(Some(self.popup_hwnd)).as_bool() {
                let _ = DestroyWindow(self.popup_hwnd);
            }
        }
    }
}

