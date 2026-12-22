//! Native pure-Rust Windows 11 System Tray Host (`Shell_TrayWnd` `WM_COPYDATA` interceptor).
//!
//! Mirror the shell notification stream without changing Explorer's Z order.
//! TaskbarCreated requests re-registration. Apps may ignore this broadcast.

use dock_core::IconBitmap;
use std::sync::{Arc, Mutex};

const NIM_ADD: u32 = 0x0000_0000;
const NIM_MODIFY: u32 = 0x0000_0001;
const NIM_DELETE: u32 = 0x0000_0002;
const NIM_SETVERSION: u32 = 0x0000_0004;

const NIF_MESSAGE: u32 = 0x0000_0001;
#[cfg(windows)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayIconEntry {
    pub owner_pid: u32,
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
    if !matches!(message, NIM_ADD | NIM_DELETE | NIM_MODIFY | NIM_SETVERSION) {
        return None;
    }
    // Some clients report the native 64-bit structure size even though
    // Shell serializes handles into the packed 32-bit wire layout.
    let size = match read_u32(8)? {
        168 => 152,
        952 if bytes.len() == 944 => 936,
        968 => 952,
        976 => 956,
        n @ (24..=956) => n as usize,
        _ => return None,
    };
    let bytes = bytes.get(..8 + size)?;
    // On 64-bit Windows, kernel handles (HWND/HICON) in SHELLTRAYDATA are 32-bit sign-extended.
    let hwnd = (read_u32(12)? as i32 as isize) as usize as u64;
    let uid = read_u32(16)?;
    let flags = read_u32(20)?;
    let callback_msg = read_u32(24)?;
    let hicon_raw = (read_u32(28)? as i32 as isize) as usize as u64;

    if hwnd == 0
        || (flags & NIF_TIP != 0 && size < 152)
        || (flags & NIF_STATE != 0 && size < 288)
        || (flags & NIF_GUID != 0 && size < 952)
        || (message == NIM_SETVERSION && size < 804)
    {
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
    let version = if message == NIM_SETVERSION && bytes.len() >= 812 {
        read_u32(808)
    } else {
        None
    };

    // szInfoTitle: 64 UTF-16 (128 bytes: 812..940), dwInfoFlags: 4 bytes (940..944), guidItem: 16 bytes (944..960).
    let guid = if (flags & NIF_GUID) != 0 && bytes.len() >= 960 {
        let mut g = [0u8; 16];
        g.copy_from_slice(&bytes[944..960]);
        if g == [0; 16] {
            return None;
        }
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
    #[cfg(windows)]
    let owner_pid = unsafe {
        let mut pid = 0;
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
            windows::Win32::Foundation::HWND(pkt.hwnd as *mut _),
            Some(&mut pid),
        );
        pid
    };
    #[cfg(not(windows))]
    let owner_pid = 0;
    let find_idx = |list: &[TrayIconEntry]| -> Option<usize> {
        if let Some(g) = pkt.guid {
            return list.iter().position(|e| e.guid == g);
        }
        list.iter()
            .position(|e| e.guid == [0; 16] && e.hwnd == pkt.hwnd && e.uid == pkt.uid)
    };

    match pkt.message {
        NIM_DELETE => {
            if let Some(idx) = find_idx(icons) {
                icons.remove(idx);
            }
        }
        NIM_SETVERSION => {
            if let Some(idx) = find_idx(icons) {
                if let Some(v @ (0 | 3 | 4)) = pkt.version {
                    icons[idx].version = v;
                }
            }
        }
        NIM_ADD | NIM_MODIFY => {
            if let Some(idx) = find_idx(icons) {
                let entry = &mut icons[idx];
                if entry.owner_pid != owner_pid || pkt.message == NIM_ADD {
                    entry.version = 0;
                    entry.hidden = false;
                    entry.callback_msg = 0;
                    entry.tooltip.clear();
                    entry.icon = None;
                }
                entry.owner_pid = owner_pid;
                entry.hwnd = pkt.hwnd;
                entry.uid = pkt.uid;
                if (pkt.flags & NIF_MESSAGE) != 0 {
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
                if icons.len() >= 512 {
                    return;
                }
                let hidden = pkt
                    .state
                    .map(|(st, mask)| (mask & NIS_HIDDEN) != 0 && (st & NIS_HIDDEN) != 0)
                    .unwrap_or(false);
                icons.push(TrayIconEntry {
                    owner_pid,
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
    last_refresh: std::cell::Cell<std::time::Instant>,
    #[cfg(windows)]
    explorer: std::cell::Cell<usize>,
    #[cfg(windows)]
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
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
                PostMessageW, RegisterClassW, SendMessageTimeoutW, SetWindowLongPtrW, SetWindowPos,
                GWLP_USERDATA, HICON, HWND_TOPMOST, SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WINDOWPOS, WM_CLOSE, WM_COPYDATA,
                WM_DESTROY, WM_USER, WM_WINDOWPOSCHANGING, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
                WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            };

            struct SpyState {
                icons: Arc<Mutex<Vec<TrayIconEntry>>>,
            }

            unsafe fn spy_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: WPARAM,
                lparam: LPARAM,
            ) -> LRESULT {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SpyState;
                if !ptr.is_null() {
                    // Do not borrow user data across calls that can pump messages.
                    let icons = Arc::clone(&(*ptr).icons);
                    let forward = || {
                        let Some(target) = crate::taskbar::find_explorer_tray_wnd() else {
                            return LRESULT(0);
                        };
                        if target == hwnd || !IsWindow(Some(target)).as_bool() {
                            return LRESULT(0);
                        }
                        let mut result = 0;
                        if SendMessageTimeoutW(
                            target,
                            msg,
                            wparam,
                            lparam,
                            SMTO_BLOCK | SMTO_ABORTIFHUNG,
                            500,
                            Some(&mut result),
                        )
                        .0 == 0
                        {
                            return LRESULT(0);
                        }
                        LRESULT(result as isize)
                    };
                    match msg {
                        WM_COPYDATA => {
                            if lparam.0 == 0 {
                                return LRESULT(0);
                            }
                            {
                                let cds = &*(lparam.0 as *const COPYDATASTRUCT);
                                if cds.dwData == 1 && !cds.lpData.is_null() && cds.cbData >= 32 {
                                    let len = (cds.cbData as usize).min(2048);
                                    let slice =
                                        std::slice::from_raw_parts(cds.lpData as *const u8, len);
                                    if let Some(pkt) = parse_shell_tray_data(slice) {
                                        let extracted =
                                            if matches!(pkt.message, NIM_ADD | NIM_MODIFY)
                                                && (pkt.flags & NIF_ICON) != 0
                                                && pkt.hicon_raw != 0
                                            {
                                                crate::icons::hicon_to_bitmap_native(HICON(
                                                    pkt.hicon_raw as *mut c_void,
                                                ))
                                            } else {
                                                None
                                            };
                                        if let Ok(mut list) = icons.lock() {
                                            apply_tray_packet(&mut list, pkt, extracted);
                                        }
                                    }
                                }
                            }
                            return forward();
                        }
                        WM_CLOSE => return LRESULT(0),
                        WM_WINDOWPOSCHANGING => {
                            if lparam.0 != 0 {
                                let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                                wp.flags &= !SWP_SHOWWINDOW;
                            }
                        }
                        WM_DESTROY => {
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                            drop(Box::from_raw(ptr));
                            return LRESULT(0);
                        }
                        _ => {}
                    }

                    // Never reflect registered broadcasts (including TaskbarCreated).
                    if (WM_USER..0xc000).contains(&msg) {
                        if msg == WM_USER + 372 {
                            if let Some(target) = crate::taskbar::find_explorer_tray_wnd() {
                                let _ = PostMessageW(Some(target), msg, wparam, lparam);
                            }
                            return LRESULT(0);
                        }
                        return forward();
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }

            let explorer = crate::taskbar::find_explorer_tray_wnd()?;
            unsafe extern "system" fn notify_proc(
                h: HWND,
                m: u32,
                w: WPARAM,
                l: LPARAM,
            ) -> LRESULT {
                DefWindowProcW(h, m, w, l)
            }
            let module = GetModuleHandleW(PCWSTR::null()).ok()?;
            let tray_class = w!("Shell_TrayWnd");
            let notify_class = w!("TrayNotifyWnd");

            let wc_tray = WNDCLASSW {
                lpfnWndProc: guarded_wnd_proc!(spy_wnd_proc),
                hInstance: HINSTANCE(module.0),
                lpszClassName: tray_class,
                ..Default::default()
            };
            if RegisterClassW(&wc_tray) == 0 {
                return None;
            }

            let wc_notify = WNDCLASSW {
                lpfnWndProc: Some(notify_proc),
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
            );
            if notify_hwnd.is_err() {
                let _ = DestroyWindow(tray_hwnd);
                return None;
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
                last_refresh: std::cell::Cell::new(std::time::Instant::now()),
                explorer: std::cell::Cell::new(explorer.0 as usize),
                _thread: Default::default(),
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
                FindWindowW, SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            };

            let own = HWND(self.tray_hwnd as *mut c_void);
            let Some(shell) = crate::taskbar::find_explorer_tray_wnd() else {
                return;
            };
            let restarted = self.explorer.replace(shell.0 as usize) != shell.0 as usize;
            if !restarted && FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() == Some(own) {
                return;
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
            if restarted {
                self.last_refresh.set(std::time::Instant::now());
                broadcast_taskbar_created();
            }
        }
    }

    /// Re-broadcasts `"TaskbarCreated"` to invite all running tray apps to register their icons.
    pub fn refresh(&self) {
        self.ensure_topmost();
        #[cfg(windows)]
        unsafe {
            if self.last_refresh.get().elapsed() < std::time::Duration::from_secs(5) {
                return;
            }
            self.last_refresh.set(std::time::Instant::now());
            broadcast_taskbar_created();
        }
    }

    /// Prunes destroyed windows and returns all active, non-hidden system tray icons.
    pub fn snapshot_icons(&self) -> Vec<TrayIconEntry> {
        let Ok(list) = self.icons.lock() else {
            return Vec::new();
        };

        #[cfg(windows)]
        let list = {
            let mut list = list;
            list.retain(|entry| crate::window_matches_process(entry.hwnd, entry.owner_pid));
            list
        };

        list.iter().filter(|e| !e.hidden).cloned().collect()
    }

    /// Looks up an active tray icon whose tooltip starts with the word `needle` (case-insensitive).
    pub fn find_by_name(&self, needle: &str) -> Option<TrayIconEntry> {
        let q = needle.to_ascii_lowercase();
        self.snapshot_icons().into_iter().find(|e| {
            e.callback_msg >= 0x400
                && e.tooltip
                    .split_whitespace()
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case(&q))
        })
    }

    /// Looks up an active tray icon belonging to one of `pids` or matching `executable`.
    /// Used as a reliable wake fallback when clicking a Dock app icon whose window is
    /// hidden-to-tray or refuses direct foreground activation.
    pub fn find_for_app(&self, pids: &[u32], executable: &str) -> Option<TrayIconEntry> {
        wake_icon(self.snapshot_icons(), pids, executable, process_exe_path)
    }
}

fn wake_icon(
    icons: Vec<TrayIconEntry>,
    pids: &[u32],
    executable: &str,
    path: impl Fn(u32) -> Option<String>,
) -> Option<TrayIconEntry> {
    if is_shared_system_host(executable) {
        return None;
    }
    let mut candidates = icons.into_iter().filter(|e| {
        !e.hidden
            && e.owner_pid != 0
            && e.owner_pid != std::process::id()
            && (0x400..=0xffff).contains(&e.callback_msg)
            && (pids.is_empty() || pids.contains(&e.owner_pid))
            && path(e.owner_pid).is_some_and(|exe| {
                !is_shared_system_host(&exe)
                    && (exe.eq_ignore_ascii_case(executable)
                        || (!pids.is_empty() && executable == format!("pid:{}", e.owner_pid)))
            })
    });
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

#[test]
fn wake_requires_unambiguous_live_identity() {
    let pid = std::process::id() + 1;
    let icon = TrayIconEntry {
        owner_pid: pid,
        hwnd: 1,
        uid: 1,
        callback_msg: 0x400,
        version: 4,
        tooltip: String::new(),
        hidden: false,
        guid: [0; 16],
        icon: None,
    };
    let find = |pids: &[u32], count, name: &str| {
        wake_icon(vec![icon.clone(); count], pids, name, |_| {
            Some(name.to_lowercase())
        })
    };
    assert!(find(&[], 1, "FlClash.exe").is_some());
    assert!(find(&[pid], 1, "FlClash.exe").is_some());
    assert!(find(&[pid + 1], 1, "FlClash.exe").is_none());
    assert!(find(&[pid], 2, "FlClash.exe").is_none());
    assert!(find(&[pid], 1, "Explorer.exe").is_none());
    assert!(find(&[], 1, "ApplicationFrameHost.exe").is_none());
}

impl Drop for SystemTrayHost {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use std::ffi::c_void;
            use windows::core::{w, PCWSTR};
            use windows::Win32::Foundation::{HINSTANCE, HWND};
            use windows::Win32::System::LibraryLoader::GetModuleHandleW;
            use windows::Win32::UI::WindowsAndMessaging::{
                DestroyWindow, IsWindow, UnregisterClassW,
            };

            // DestroyWindow also destroys the child.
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

#[cfg(any(windows, test))]
fn callback_args(version: u32, uid: u32, event: u32, x: i32, y: i32) -> (usize, isize) {
    if version == 4 {
        let pos = x as u16 as u32 | ((y as u16 as u32) << 16);
        (pos as usize, ((event & 0xffff) | (uid << 16)) as isize)
    } else {
        (uid as usize, event as isize)
    }
}

/// Preserve per-icon state for shared system hosts and runtimes.
pub fn is_shared_system_host(exe_path: &str) -> bool {
    let base = exe_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe_path)
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "explorer.exe"
            | "sihost.exe"
            | "rundll32.exe"
            | "dllhost.exe"
            | "svchost.exe"
            | "taskhostw.exe"
            | "applicationframehost.exe"
            | "shellexperiencehost.exe"
            | "securityhealthsystray.exe"
            | "systemsettings.exe"
            | "conhost.exe"
            | "cmd.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "python.exe"
            | "pythonw.exe"
            | "javaw.exe"
            | "java.exe"
            | "node.exe"
            | "electron.exe"
            | "wslhost.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "msiexec.exe"
    )
}

/// Resolves the full executable path of a running process ID (e.g. to invoke `PixPin.exe`
/// directly on the exact running binary without guessing install directories).
pub fn process_exe_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    #[cfg(windows)]
    unsafe {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };

        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let s = String::from_utf16(buf.get(..len as usize)?).ok()?;
        (!s.is_empty()).then_some(s)
    }

    #[cfg(not(windows))]
    {
        None
    }
}

/// Dispatches an authentic native left/double/right click directly to a tray icon's owning app.
pub fn dispatch_tray_click(
    icon: &TrayIconEntry,
    kind: TrayClickKind,
    screen_x: i32,
    screen_y: i32,
) -> bool {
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
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if !IsWindow(Some(hwnd)).as_bool()
            || !(WM_USER..=0xffff).contains(&icon.callback_msg)
            || pid == 0
            || pid == std::process::id()
            || pid != icon.owner_pid
        {
            return false;
        }
        let _ = AllowSetForegroundWindow(pid);
        let mut delivered = false;
        let mut send = |event_msg: u32| {
            let (w, l) = callback_args(icon.version, icon.uid, event_msg, screen_x, screen_y);
            delivered |= SendNotifyMessageW(hwnd, icon.callback_msg, WPARAM(w), LPARAM(l)).is_ok();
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
        delivered
    }

    #[cfg(not(windows))]
    {
        let _ = (icon, kind, screen_x, screen_y);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_wire_packet(
        msg: u32,
        hwnd: u32,
        uid: u32,
        flags: u32,
        tip: &str,
        version: u32,
    ) -> Vec<u8> {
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

    #[test]
    fn truncated_wire_fields_and_bad_sizes_are_rejected() {
        let mut b = build_wire_packet(NIM_ADD, 1, 0, NIF_GUID, "", 0);
        b[944] = 1;
        for n in 0..b.len() {
            assert!(parse_shell_tray_data(&b[..n]).is_none());
        }
        for size in [0u32, 23, 152, 936, u32::MAX] {
            b[8..12].copy_from_slice(&size.to_le_bytes());
            assert!(parse_shell_tray_data(&b).is_none());
        }
    }
    #[test]
    fn guid_identity_and_hidden_mask() {
        let mut list = vec![];
        let mut b = build_wire_packet(NIM_ADD, 1, 0, NIF_GUID | NIF_STATE, "", 0);
        b[288] = 1;
        b[292] = 1;
        for id in [1, 2] {
            b[944] = id;
            apply_tray_packet(&mut list, parse_shell_tray_data(&b).unwrap(), None);
        }
        assert_eq!(list.len(), 2);
        b[4] = 1;
        b[288] = 0;
        apply_tray_packet(&mut list, parse_shell_tray_data(&b).unwrap(), None);
        assert!(list[0].hidden && !list[1].hidden);
    }
    #[test]
    fn v4_signed_coordinates_and_legacy_ids() {
        assert_eq!(
            callback_args(4, 0x12345, 0x7b, -2, -3),
            (0xfffdfffe, 0x2345007b)
        );
        assert_eq!(callback_args(3, 0x12345, 0x7b, -2, -3), (0x12345, 0x7b));
    }
}
