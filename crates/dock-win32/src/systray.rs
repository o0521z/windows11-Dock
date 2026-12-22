//! Native pure-Rust Windows 11 System Tray Host (`Shell_TrayWnd` `WM_COPYDATA` interceptor).
//!
//! Architecture proven by Cairo Shell (`ManagedShell`), `zebar` (`systray-util`), and `Seelen-UI`:
//! - Creates a strictly hidden top-level `"Shell_TrayWnd"` spy window (with child `"TrayNotifyWnd"`)
//!   positioned ahead of Explorer's hidden `Shell_TrayWnd` in Z-order.
//! - Intercepts `WM_COPYDATA` (`dwData == 1`, `SHELLTRAYDATA`) packets sent by `shell32.dll`
//!   whenever any app calls `Shell_NotifyIcon(NIM_ADD / NIM_MODIFY / NIM_DELETE / NIM_SETVERSION)`.
//! - **Always forwards** `WM_COPYDATA` and `WM_USER..` messages onward to Explorer's real
//!   `Shell_TrayWnd` so native Windows shell state remains 100% intact if the dock exits.
//! - Broadcasts `RegisterWindowMessageW("TaskbarCreated")` on startup so all already-running tray
//!   apps (WeChat, PixPin, Steam, NVIDIA, TranslucentTB, Security, USB, etc.) immediately populate
//!   our built-in tray drawer with **zero bottom-right flash**.

use dock_core::IconBitmap;
use std::sync::{Arc, Mutex};

const NIM_ADD: u32 = 0x0000_0000;
const NIM_MODIFY: u32 = 0x0000_0001;
const NIM_DELETE: u32 = 0x0000_0002;
const NIM_SETVERSION: u32 = 0x0000_0004;

const NIF_MESSAGE: u32 = 0x0000_0001;
const NIF_ICON: u32 = 0x0000_0002;
const NIF_TIP: u32 = 0x0000_0004;
const NIF_STATE: u32 = 0x0000_0008;
const NIF_GUID: u32 = 0x0000_0020;

const NIS_HIDDEN: u32 = 0x0000_0001;

/// Mouse interaction types dispatched directly to a tray icon's owning application window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayClickKind {
    LeftClick,
    DoubleClick,
    RightClick,
}

/// Live system tray icon tracked natively by `SystemTrayHost`.
#[derive(Debug, Clone)]
pub struct TrayIconEntry {
    pub hwnd: u64,
    pub uid: u32,
    pub callback_msg: u32,
    pub version: u32,
    pub tooltip: String,
    pub hidden: bool,
    pub guid: [u8; 16],
    pub icon: Option<IconBitmap>,
}

/// Parsed fields extracted safely from a `SHELLTRAYDATA` (`WM_COPYDATA` `dwData == 1`) byte slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTrayPacket {
    pub message: u32,
    pub hwnd: u64,
    pub uid: u32,
    pub flags: u32,
    pub callback_msg: u32,
    pub hicon_raw: u64,
    pub tooltip: Option<String>,
    pub state: Option<(u32, u32)>,
    pub version: Option<u32>,
    pub guid: Option<[u8; 16]>,
}

/// Safely unpacks `SHELLTRAYDATA` (which embeds 32-bit wire handles even on x64 Windows)
/// without reading past the caller-supplied `cbData` slice.
pub fn parse_shell_tray_data(bytes: &[u8]) -> Option<ParsedTrayPacket> {
    // Header: dwUnknown (4) + dwMessage (4) + cbSize (4) + hWnd (4) + uID (4) + uFlags (4)
    //         + uCallbackMessage (4) + hIcon (4) = 32 bytes minimum.
    if bytes.len() < 32 {
        return None;
    }

    let read_u32 = |off: usize| -> Option<u32> {
        let s = bytes.get(off..off + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };

    let message = read_u32(4)?;
    let _cb_size = read_u32(8)?;
    // On 64-bit Windows, kernel handles (HWND/HICON) in SHELLTRAYDATA are 32-bit sign-extended.
    let hwnd = (read_u32(12)? as i32 as isize) as usize as u64;
    let uid = read_u32(16)?;
    let flags = read_u32(20)?;
    let callback_msg = read_u32(24)?;
    let hicon_raw = (read_u32(28)? as i32 as isize) as usize as u64;

    if hwnd == 0 {
        return None;
    }

    // szTip: 128 UTF-16 code units starting at byte offset 32 (256 bytes -> offset 288).
    let tooltip = if (flags & NIF_TIP) != 0 && bytes.len() >= 32 + 2 {
        let tip_end = (32 + 256).min(bytes.len());
        let tip_slice = &bytes[32..tip_end];
        let mut units = Vec::with_capacity(128);
        for pair in tip_slice.chunks_exact(2) {
            let w = u16::from_le_bytes([pair[0], pair[1]]);
            if w == 0 {
                break;
            }
            units.push(w);
        }
        Some(String::from_utf16_lossy(&units).trim().to_string())
    } else {
        None
    };

    // dwState (offset 288), dwStateMask (offset 292).
    let state = if (flags & NIF_STATE) != 0 && bytes.len() >= 296 {
        Some((read_u32(288)?, read_u32(292)?))
    } else {
        None
    };

    // szInfo: 256 UTF-16 code units (512 bytes: offset 296..808), then uVersion at offset 808.
    let version = if (message == NIM_SETVERSION || message == NIM_ADD || message == NIM_MODIFY)
        && bytes.len() >= 812
    {
        read_u32(808)
    } else {
        None
    };

    // szInfoTitle: 64 UTF-16 (128 bytes: 812..940), dwInfoFlags: 4 bytes (940..944), guidItem: 16 bytes (944..960).
    let guid = if (flags & NIF_GUID) != 0 && bytes.len() >= 960 {
        let mut g = [0u8; 16];
        g.copy_from_slice(&bytes[944..960]);
        Some(g)
    } else {
        None
    };

    Some(ParsedTrayPacket {
        message,
        hwnd,
        uid,
        flags,
        callback_msg,
        hicon_raw,
        tooltip,
        state,
        version,
        guid,
    })
}

/// Applies a parsed `SHELLTRAYDATA` packet into the live icon list.
pub fn apply_tray_packet(
    icons: &mut Vec<TrayIconEntry>,
    pkt: ParsedTrayPacket,
    extracted_icon: Option<IconBitmap>,
) {
    let find_idx = |list: &[TrayIconEntry]| -> Option<usize> {
        if let Some(g) = pkt.guid {
            if g != [0u8; 16] {
                if let Some(pos) = list.iter().position(|e| e.guid == g) {
                    return Some(pos);
                }
            }
        }
        list.iter()
            .position(|e| e.hwnd == pkt.hwnd && e.uid == pkt.uid)
    };

    match pkt.message {
        NIM_DELETE => {
            if let Some(idx) = find_idx(icons) {
                icons.remove(idx);
            }
        }
        NIM_SETVERSION => {
            if let Some(idx) = find_idx(icons) {
                if let Some(v) = pkt.version {
                    icons[idx].version = v;
                }
            }
        }
        NIM_ADD | NIM_MODIFY => {
            if let Some(idx) = find_idx(icons) {
                let entry = &mut icons[idx];
                entry.hwnd = pkt.hwnd;
                entry.uid = pkt.uid;
                if (pkt.flags & NIF_MESSAGE) != 0 && pkt.callback_msg != 0 {
                    entry.callback_msg = pkt.callback_msg;
                }
                if let Some(tip) = pkt.tooltip {
                    entry.tooltip = tip;
                }
                if let Some((st, mask)) = pkt.state {
                    if (mask & NIS_HIDDEN) != 0 {
                        entry.hidden = (st & NIS_HIDDEN) != 0;
                    }
                }
                if let Some(g) = pkt.guid {
                    if g != [0u8; 16] {
                        entry.guid = g;
                    }
                }
                if let Some(bmp) = extracted_icon {
                    entry.icon = Some(bmp);
                }
            } else {
                let hidden = pkt
                    .state
                    .map(|(st, mask)| (mask & NIS_HIDDEN) != 0 && (st & NIS_HIDDEN) != 0)
                    .unwrap_or(false);
                icons.push(TrayIconEntry {
                    hwnd: pkt.hwnd,
                    uid: pkt.uid,
                    callback_msg: if (pkt.flags & NIF_MESSAGE) != 0 {
                        pkt.callback_msg
                    } else {
                        0
                    },
                    version: 0,
                    tooltip: pkt.tooltip.unwrap_or_default(),
                    hidden,
                    guid: pkt.guid.unwrap_or([0u8; 16]),
                    icon: extracted_icon,
                });
            }
        }
        _ => {}
    }
}

/// Active native Windows 11 system tray interceptor.
pub struct SystemTrayHost {
    icons: Arc<Mutex<Vec<TrayIconEntry>>>,
    #[cfg(windows)]
    tray_hwnd: usize,
    #[cfg(windows)]
    notify_hwnd: usize,
}

impl SystemTrayHost {
    /// Registers our hidden `"Shell_TrayWnd"` spy window above Explorer's hidden taskbar
    /// and broadcasts `"TaskbarCreated"` so all running tray apps populate immediately.
    pub fn start() -> Option<Self> {
        let icons = Arc::new(Mutex::new(Vec::<TrayIconEntry>::new()));

        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
            use windows::Win32::System::DataExchange::COPYDATASTRUCT;
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, IsWindow,
                PostMessageW, RegisterClassW, SendMessageW, SetWindowLongPtrW, SetWindowPos,
                GWLP_USERDATA, GWL_STYLE, HICON, HWND_BOTTOM, HWND_TOPMOST, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WINDOWPOS, WM_ACTIVATEAPP, WM_COMMAND,
                WM_COPYDATA, WM_DESTROY, WM_USER, WM_WINDOWPOSCHANGED, WNDCLASSW, WS_CHILD,
                WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
            };

            struct SpyState {
                icons: Arc<Mutex<Vec<TrayIconEntry>>>,
            }

            unsafe extern "system" fn spy_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SpyState;
                if !ptr.is_null() {
                    let state = &*ptr;
                    match msg {
                        WM_COPYDATA => {
                            if lparam.0 != 0 {
                                let cds = &*(lparam.0 as *const COPYDATASTRUCT);
                                if cds.dwData == 1 && !cds.lpData.is_null() && cds.cbData >= 32 {
                                    let len = (cds.cbData as usize).min(2048);
                                    let slice = std::slice::from_raw_parts(
                                        cds.lpData as *const u8,
                                        len,
                                    );
                                    if let Some(pkt) = parse_shell_tray_data(slice) {
                                        let extracted = if (pkt.flags & NIF_ICON) != 0
                                            && pkt.hicon_raw != 0
                                        {
                                            crate::icons::hicon_to_bitmap(
                                                HICON(pkt.hicon_raw as *mut c_void),
                                                32,
                                            )
                                            .or_else(|| {
                                                crate::icons::extract_window_icon(pkt.hwnd, 32)
                                            })
                                        } else if pkt.message == NIM_ADD {
                                            crate::icons::extract_window_icon(pkt.hwnd, 32)
                                        } else {
                                            None
                                        };
                                        if let Ok(mut list) = state.icons.lock() {
                                            apply_tray_packet(&mut list, pkt, extracted);
                                        }
                                    }
                                }
                            }
                            // Always forward to Explorer's real Shell_TrayWnd so native state stays intact.
                            if let Some(explorer) = crate::taskbar::find_explorer_tray_wnd() {
                                if IsWindow(Some(explorer)).as_bool() {
                                    return SendMessageW(explorer, msg, wparam, lparam);
                                }
                            }
                            return LRESULT(1);
                        }
                        WM_WINDOWPOSCHANGED => {
                            if lparam.0 != 0 {
                                let wp = &*(lparam.0 as *const WINDOWPOS);
                                if (wp.flags & SWP_SHOWWINDOW).0 != 0 {
                                    // Never let the hidden spy window become visually shown.
                                    let st = GetWindowLongPtrW(hwnd, GWL_STYLE);
                                    SetWindowLongPtrW(hwnd, GWL_STYLE, st & !(WS_VISIBLE.0 as isize));
                                }
                            }
                        }
                        WM_DESTROY => {
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                            drop(Box::from_raw(ptr));
                            return LRESULT(0);
                        }
                        _ => {}
                    }

                    // Forward shell / user commands to Explorer's real Shell_TrayWnd.
                    if msg == WM_ACTIVATEAPP || msg == WM_COMMAND || msg >= WM_USER {
                        if let Some(explorer) = crate::taskbar::find_explorer_tray_wnd() {
                            if IsWindow(Some(explorer)).as_bool() {
                                if msg == WM_USER + 372 {
                                    let _ = PostMessageW(Some(explorer), msg, wparam, lparam);
                                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                                }
                                return SendMessageW(explorer, msg, wparam, lparam);
                            }
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            let module = GetModuleHandleW(PCWSTR::null()).ok()?;
            let tray_class = w!("Shell_TrayWnd");
            let notify_class = w!("TrayNotifyWnd");

            let wc_tray = WNDCLASSW {
                lpfnWndProc: Some(spy_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: tray_class,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc_tray);

            let wc_notify = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: HINSTANCE(module.0),
                lpszClassName: notify_class,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc_notify);

            let tray_hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                tray_class,
                w!(""),
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .ok()?;

            let state_ptr = Box::into_raw(Box::new(SpyState {
                icons: Arc::clone(&icons),
            }));
            SetWindowLongPtrW(tray_hwnd, GWLP_USERDATA, state_ptr as isize);
            if GetWindowLongPtrW(tray_hwnd, GWLP_USERDATA) != state_ptr as isize {
                drop(Box::from_raw(state_ptr));
                let _ = DestroyWindow(tray_hwnd);
                return None;
            }

            let notify_hwnd = CreateWindowExW(
                Default::default(),
                notify_class,
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                1,
                1,
                Some(tray_hwnd),
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
            .unwrap_or_default();

            // Place Explorer's hidden Shell_TrayWnd below our spy so FindWindow("Shell_TrayWnd")
            // reaches our spy first, then broadcast TaskbarCreated so all apps re-register icons.
            if let Some(explorer) = crate::taskbar::find_explorer_tray_wnd() {
                let _ = SetWindowPos(
                    explorer,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            let _ = SetWindowPos(
                tray_hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );

            broadcast_taskbar_created();

            Some(Self {
                icons,
                tray_hwnd: tray_hwnd.0 as usize,
                notify_hwnd: notify_hwnd.0 as usize,
            })
        }

        #[cfg(not(windows))]
        {
            Some(Self { icons })
        }
    }

    /// Keeps our hidden `Shell_TrayWnd` spy ahead of Explorer's taskbar in Z-order.
    pub fn ensure_topmost(&self) {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                FindWindowW, SetWindowPos, HWND_BOTTOM, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE,
            };

            let own = HWND(self.tray_hwnd as *mut c_void);
            if FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() == Some(own) {
                return;
            }
            if let Some(explorer) = crate::taskbar::find_explorer_tray_wnd() {
                let _ = SetWindowPos(
                    explorer,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
            let _ = SetWindowPos(
                own,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    /// Re-broadcasts `"TaskbarCreated"` to invite all running tray apps to register their icons.
    pub fn refresh(&self) {
        self.ensure_topmost();
        #[cfg(windows)]
        unsafe {
            broadcast_taskbar_created();
        }
    }

    /// Prunes destroyed windows and returns all active, non-hidden system tray icons.
    pub fn snapshot_icons(&self) -> Vec<TrayIconEntry> {
        let Ok(mut list) = self.icons.lock() else {
            return Vec::new();
        };

        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::IsWindow;
            list.retain(|entry| IsWindow(Some(HWND(entry.hwnd as *mut c_void))).as_bool());
        }

        list.iter()
            .filter(|e| !e.hidden)
            .cloned()
            .collect()
    }

    /// Looks up an active tray icon whose tooltip contains `needle` (case-insensitive).
    pub fn find_by_name(&self, needle: &str) -> Option<TrayIconEntry> {
        let q = needle.to_ascii_lowercase();
        self.snapshot_icons()
            .into_iter()
            .find(|e| e.tooltip.to_ascii_lowercase().contains(&q))
    }
}

impl Drop for SystemTrayHost {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{HINSTANCE, HWND};
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow, UnregisterClassW};

            if self.notify_hwnd != 0 {
                let h = HWND(self.notify_hwnd as *mut c_void);
                if IsWindow(Some(h)).as_bool() {
                    let _ = DestroyWindow(h);
                }
            }
            if self.tray_hwnd != 0 {
                let h = HWND(self.tray_hwnd as *mut c_void);
                if IsWindow(Some(h)).as_bool() {
                    let _ = DestroyWindow(h);
                }
            }
            if let Ok(module) = GetModuleHandleW(PCWSTR::null()) {
                let _ = UnregisterClassW(w!("TrayNotifyWnd"), Some(HINSTANCE(module.0)));
                let _ = UnregisterClassW(w!("Shell_TrayWnd"), Some(HINSTANCE(module.0)));
            }
            // Let Windows Explorer cleanly reclaim all tray icons on exit.
            broadcast_taskbar_created();
        }
    }
}

#[cfg(windows)]
unsafe fn broadcast_taskbar_created() {
    use windows::core::w;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        RegisterWindowMessageW, SendNotifyMessageW, HWND_BROADCAST,
    };

    let msg = RegisterWindowMessageW(w!("TaskbarCreated"));
    if msg != 0 {
        let _ = SendNotifyMessageW(HWND_BROADCAST, msg, WPARAM(0), LPARAM(0));
    }
}

/// Dispatches an authentic native left/double/right click directly to a tray icon's owning app.
pub fn dispatch_tray_click(
    icon: &TrayIconEntry,
    kind: TrayClickKind,
    screen_x: i32,
    screen_y: i32,
) {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, GetWindowThreadProcessId, IsWindow, SendNotifyMessageW,
            WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN,
            WM_RBUTTONUP, WM_USER,
        };

        const NIN_SELECT: u32 = WM_USER;

        let hwnd = HWND(icon.hwnd as *mut c_void);
        if !IsWindow(Some(hwnd)).as_bool() || icon.callback_msg == 0 {
            return;
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }

        let mouse_packed =
            ((screen_x as i16 as u16) as u32) | (((screen_y as i16 as u16) as u32) << 16);

        let send = |event_msg: u32| {
            let (wparam, lparam) = if icon.version >= 4 {
                (
                    WPARAM(mouse_packed as usize),
                    LPARAM(((event_msg & 0xFFFF) | ((icon.uid & 0xFFFF) << 16)) as usize as isize),
                )
            } else {
                (WPARAM(icon.uid as usize), LPARAM(event_msg as usize as isize))
            };
            let _ = SendNotifyMessageW(hwnd, icon.callback_msg, wparam, lparam);
        };

        match kind {
            TrayClickKind::LeftClick => {
                send(WM_LBUTTONDOWN);
                send(WM_LBUTTONUP);
                if icon.version >= 3 {
                    send(NIN_SELECT);
                }
            }
            TrayClickKind::DoubleClick => {
                send(WM_LBUTTONDBLCLK);
                send(WM_LBUTTONUP);
            }
            TrayClickKind::RightClick => {
                send(WM_RBUTTONDOWN);
                send(WM_RBUTTONUP);
                if icon.version >= 3 {
                    send(WM_CONTEXTMENU);
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (icon, kind, screen_x, screen_y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_wire_packet(msg: u32, hwnd: u32, uid: u32, flags: u32, tip: &str, version: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 960];
        buf[4..8].copy_from_slice(&msg.to_le_bytes());
        buf[8..12].copy_from_slice(&(952u32).to_le_bytes());
        buf[12..16].copy_from_slice(&hwnd.to_le_bytes());
        buf[16..20].copy_from_slice(&uid.to_le_bytes());
        buf[20..24].copy_from_slice(&flags.to_le_bytes());
        buf[24..28].copy_from_slice(&(0x8001u32).to_le_bytes());
        for (i, u) in tip.encode_utf16().take(127).enumerate() {
            let off = 32 + i * 2;
            buf[off..off + 2].copy_from_slice(&u.to_le_bytes());
        }
        buf[808..812].copy_from_slice(&version.to_le_bytes());
        buf
    }

    #[test]
    fn parses_and_tracks_add_modify_version_and_delete_tray_packets() {
        let mut icons = Vec::new();
        let add = build_wire_packet(NIM_ADD, 0x1234, 7, NIF_MESSAGE | NIF_TIP, "微信", 0);
        let pkt = parse_shell_tray_data(&add).expect("valid add");
        assert_eq!(pkt.hwnd, 0x1234);
        assert_eq!(pkt.tooltip.as_deref(), Some("微信"));
        apply_tray_packet(&mut icons, pkt, None);
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].tooltip, "微信");

        let ver = build_wire_packet(NIM_SETVERSION, 0x1234, 7, 0, "", 4);
        apply_tray_packet(&mut icons, parse_shell_tray_data(&ver).unwrap(), None);
        assert_eq!(icons[0].version, 4);

        let modify = build_wire_packet(NIM_MODIFY, 0x1234, 7, NIF_TIP, "PixPin", 4);
        apply_tray_packet(&mut icons, parse_shell_tray_data(&modify).unwrap(), None);
        assert_eq!(icons[0].tooltip, "PixPin");

        let del = build_wire_packet(NIM_DELETE, 0x1234, 7, 0, "", 4);
        apply_tray_packet(&mut icons, parse_shell_tray_data(&del).unwrap(), None);
        assert!(icons.is_empty());
    }

    #[test]
    fn rejects_truncated_or_null_hwnd_packets() {
        assert!(parse_shell_tray_data(&[0u8; 16]).is_none());
        let null_hwnd = build_wire_packet(NIM_ADD, 0, 1, NIF_TIP, "Bad", 0);
        assert!(parse_shell_tray_data(&null_hwnd).is_none());
    }
}
