//! Native Windows right-click context menu for dock icons and full dock settings (Chinese UI).

use dock_core::ContextMenuAction;

/// State flags used to render checked toggles in the dock's native right-click menu.
#[derive(Debug, Clone, Copy)]
pub struct DockMenuFlags {
    pub only_show_minimized: bool,
    pub hide_on_maximized: bool,
    pub separate_blocks: bool,
    pub auto_hide: bool,
    pub hide_native_taskbar: bool,
    pub start_with_windows: bool,
}

/// Displays a native Win32 popup menu at `(screen_x, screen_y)`.
///
/// If `item_context` is `Some((is_pinned, is_running))`, icon actions appear at the top;
/// Dock appearance & behavior settings are always accessible below so users can configure
/// the dock directly with a single right-click (matching Astradock's UX).
pub fn show_dock_context_menu(
    owner_raw_hwnd: usize,
    screen_x: i32,
    screen_y: i32,
    item_context: Option<(bool, bool)>,
    flags: DockMenuFlags,
) -> Option<ContextMenuAction> {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            AppendMenuW, CreatePopupMenu, DestroyMenu, SetForegroundWindow, TrackPopupMenuEx,
            MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
            TPM_NONOTIFY, TPM_RETURNCMD,
        };

        const CMD_OPEN: usize = 1001;
        const CMD_TOGGLE_PIN: usize = 1002;
        const CMD_CLOSE_ALL: usize = 1003;
        const CMD_TOGGLE_MINIMIZED_ONLY: usize = 2000;
        const CMD_TOGGLE_HIDE_ON_MAXIMIZED: usize = 2007;
        const CMD_CYCLE_THEME: usize = 2001;
        const CMD_TOGGLE_BLOCKS: usize = 2002;
        const CMD_TOGGLE_AUTOHIDE: usize = 2003;
        const CMD_TOGGLE_TASKBAR: usize = 2004;
        const CMD_TOGGLE_AUTOSTART: usize = 2005;
        const CMD_OPEN_CONFIG: usize = 2006;
        const CMD_QUIT_DOCK: usize = 2999;

        let menu = CreatePopupMenu().ok()?;

        if let Some((is_pinned, is_running)) = item_context {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_OPEN,
                if is_running {
                    w!("还原 / 聚焦窗口")
                } else {
                    w!("打开应用")
                },
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CMD_TOGGLE_PIN,
                if is_pinned {
                    w!("从 Dock 取消固定")
                } else {
                    w!("固定到 Dock")
                },
            );
            if is_running {
                let _ = AppendMenuW(menu, MF_STRING, CMD_CLOSE_ALL, w!("关闭窗口"));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }

        let check = |on: bool| if on { MF_STRING | MF_CHECKED } else { MF_STRING | MF_UNCHECKED };

        let _ = AppendMenuW(
            menu,
            check(flags.only_show_minimized),
            CMD_TOGGLE_MINIMIZED_ONLY,
            w!("仅显示最小化应用"),
        );
        let _ = AppendMenuW(
            menu,
            check(flags.hide_on_maximized),
            CMD_TOGGLE_HIDE_ON_MAXIMIZED,
            w!("全屏/最大化时折叠为唤醒条"),
        );
        let _ = AppendMenuW(menu, MF_STRING, CMD_CYCLE_THEME, w!("切换玻璃主题"));
        let _ = AppendMenuW(
            menu,
            check(flags.separate_blocks),
            CMD_TOGGLE_BLOCKS,
            w!("独立胶囊分块"),
        );
        let _ = AppendMenuW(
            menu,
            check(flags.auto_hide),
            CMD_TOGGLE_AUTOHIDE,
            w!("自动隐藏 Dock"),
        );
        let _ = AppendMenuW(
            menu,
            check(flags.hide_native_taskbar),
            CMD_TOGGLE_TASKBAR,
            w!("隐藏原生任务栏"),
        );
        let _ = AppendMenuW(
            menu,
            check(flags.start_with_windows),
            CMD_TOGGLE_AUTOSTART,
            w!("开机自启"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CONFIG, w!("编辑配置文件 (config.toml)"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT_DOCK, w!("退出 Windows11 Dock"));

        let hwnd = HWND(owner_raw_hwnd as *mut c_void);
        let _ = SetForegroundWindow(hwnd);

        let tpm_flags = (TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN | TPM_BOTTOMALIGN).0;
        let selected = TrackPopupMenuEx(menu, tpm_flags, screen_x, screen_y, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);

        match selected {
            CMD_OPEN => Some(ContextMenuAction::OpenOrFocus),
            CMD_TOGGLE_PIN => Some(ContextMenuAction::TogglePin),
            CMD_CLOSE_ALL => Some(ContextMenuAction::CloseAllWindows),
            CMD_TOGGLE_MINIMIZED_ONLY => Some(ContextMenuAction::ToggleOnlyMinimized),
            CMD_TOGGLE_HIDE_ON_MAXIMIZED => Some(ContextMenuAction::ToggleHideOnMaximized),
            CMD_CYCLE_THEME => Some(ContextMenuAction::CycleTheme),
            CMD_TOGGLE_BLOCKS => Some(ContextMenuAction::ToggleSeparateBlocks),
            CMD_TOGGLE_AUTOHIDE => Some(ContextMenuAction::ToggleAutoHide),
            CMD_TOGGLE_TASKBAR => Some(ContextMenuAction::ToggleNativeTaskbar),
            CMD_TOGGLE_AUTOSTART => Some(ContextMenuAction::ToggleStartWithWindows),
            CMD_OPEN_CONFIG => Some(ContextMenuAction::OpenConfigFile),
            CMD_QUIT_DOCK => Some(ContextMenuAction::QuitDock),
            _ => None,
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (owner_raw_hwnd, screen_x, screen_y, item_context, flags);
        None
    }
}

/// Sends a graceful `WM_CLOSE` message to the given top-level window.
pub fn close_window(raw_hwnd: u64) {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

        let hwnd = HWND(raw_hwnd as *mut c_void);
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }

    #[cfg(not(windows))]
    {
        let _ = raw_hwnd;
    }
}
