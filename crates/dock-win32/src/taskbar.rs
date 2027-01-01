//! Controls visibility and work-area reclamation of the native Windows 11 taskbar
//! (`Shell_TrayWnd` and `Shell_SecondaryTrayWnd`), following proven techniques from
//! open-source Windows 11 dock/taskbar-hiding projects (TaskbarHider & Seelen-UI):
//!
//! 1. On startup hide, record whether the native taskbar was originally auto-hidden via
//!    `SHAppBarMessage(ABM_GETSTATE)`. If it was pinned, switch it to `ABS_AUTOHIDE`
//!    **once** (never in a loop, preventing `explorer.exe` instability) so Windows stops
//!    reserving the bottom ~48px band.
//! 2. Conceal `Shell_TrayWnd` / `Shell_SecondaryTrayWnd` with a fully transparent layered
//!    style, then hide them via `ShowWindow(SW_HIDE)` so minimize/restore cannot flash the
//!    original taskbar.
//! 3. Expand every monitor's desktop work area to full screen via
//!    `SystemParametersInfoW(SPI_SETWORKAREA, ..., SPIF_SENDCHANGE)` so maximized apps
//!    truly fill 100% of the display with zero bottom gap.
//! 4. Disable native minimize/restore animations that otherwise travel to the hidden
//!    taskbar rectangle.
//! 5. On normal exit (`Drop`) or crash (`dock-watchdog`), restore the original taskbar,
//!    layered opacity, work area, and animation state cleanly.

use tracing::info;

use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) static SHELL_WAKE: std::sync::Mutex<()> = std::sync::Mutex::new(());
static MANAGED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
pub(crate) fn manages_tray() -> bool {
    MANAGED.load(Ordering::Acquire)
}

// Monitor bounds followed by its original work rectangle, in physical pixels.
pub type WorkArea = [i32; 8];

pub fn snapshot_work_areas() -> Vec<WorkArea> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONULL,
        };
        return crate::sysinfo::enumerate_monitors().into_iter().filter_map(|m| {
            let h = MonitorFromPoint(POINT { x: m.left, y: m.top }, MONITOR_DEFAULTTONULL);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(h, &mut info).as_bool() {
                return None;
            }
            let (b, w) = (info.rcMonitor, info.rcWork);
            Some([b.left, b.top, b.right, b.bottom, w.left, w.top, w.right, w.bottom])
        }).collect();
    }
    #[cfg(not(windows))]
    Vec::new()
}

pub fn restore_work_areas(areas: &[WorkArea]) {
    // Leave reconfigured displays and newer AppBar reservations alone.
    let current = snapshot_work_areas();
    for &[x, y, r, b, left, top, right, bottom] in areas {
        if current.contains(&[x, y, r, b, x, y, r, b])
            && [x, y, r, b] != [left, top, right, bottom]
            && x <= left && left < right && right <= r
            && y <= top && top < bottom && bottom <= b
        {
            set_work_area([left, top, right, bottom]);
        }
    }
}

/// RAII guard that hides the Windows taskbar on creation, reclaims full-screen work area,
/// suppresses accidental system resurrection while active, and restores cleanly on `Drop`.
pub struct TaskbarGuard {
    areas: Vec<WorkArea>,
    hidden: bool,
    restore_pinned: bool,
    restore_min_animate: Option<i32>,
}

impl TaskbarGuard {
    pub fn hide() -> Self {
        Self::hide_with_snapshot(!is_native_taskbar_autohide(), snapshot_work_areas())
    }

    pub fn hide_with_snapshot(restore_pinned: bool, areas: Vec<WorkArea>) -> Self {
        MANAGED.store(true, Ordering::Release);
        if restore_pinned {
            set_native_taskbar_autohide(true);
        }
        set_native_taskbar_visible(false);
        expand_work_area_to_fullscreen();
        let restore_min_animate = minimize_animation();
        if restore_min_animate == Some(1) {
            set_minimize_animation(false);
        }
        Self {
            areas,
            hidden: true,
            restore_pinned,
            restore_min_animate,
        }
    }

    /// Re-hides primary/secondary Windows 11 taskbars if Windows unexpectedly showed them again.
    /// Never calls `ABM_SETSTATE` repeatedly (avoids crashing `explorer.exe`).
    /// Returns `true` if any resurrected taskbar was re-hidden.
    pub fn ensure_hidden(&self) -> bool {
        if !self.hidden {
            return false;
        }
        let rehidden = rehide_native_taskbar();
        if rehidden {
            expand_work_area_to_fullscreen();
        }
        rehidden
    }

    pub fn restore(mut self) {
        self.restore_inner();
    }

    fn restore_inner(&mut self) {
        if self.hidden {
            MANAGED.store(false, Ordering::Release);
            if self.restore_pinned {
                set_native_taskbar_autohide(false);
            }
            if self.restore_min_animate == Some(1) {
                set_minimize_animation(true);
            }
            set_native_taskbar_visible(true);
            restore_work_areas(&self.areas);
            self.hidden = false;
        }
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        self.restore_inner();
    }
}

/// Locates Windows Explorer's real primary taskbar (`Shell_TrayWnd`), explicitly skipping
/// any hidden `Shell_TrayWnd` spy window hosted by our own process (`SystemTrayHost`).
#[cfg(windows)]
pub fn find_explorer_tray_wnd() -> Option<windows::Win32::Foundation::HWND> {
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};

        // The watchdog and any other shell proxies have different PIDs too.
        let shell = windows::Win32::UI::WindowsAndMessaging::GetShellWindow();
        let mut shell_pid = 0;
        GetWindowThreadProcessId(shell, Some(&mut shell_pid));
        if shell_pid == 0 || shell_pid == std::process::id() { return None; }
        let mut seen = std::collections::HashSet::new();
        let mut cursor = None;
        while let Ok(hwnd) = FindWindowExW(None, cursor, w!("Shell_TrayWnd"), PCWSTR::null()) {
            if !seen.insert(hwnd.0) {
                break;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == shell_pid {
                return Some(hwnd);
            }
            cursor = Some(hwnd);
        }
        None
    }
}

/// Returns `true` if the native Windows 11 taskbar is currently configured to auto-hide.
pub fn is_native_taskbar_autohide() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABS_AUTOHIDE, APPBARDATA};

        let hwnd = find_explorer_tray_wnd().unwrap_or_default();
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            ..Default::default()
        };
        let state = SHAppBarMessage(ABM_GETSTATE, &mut abd);
        (state & (ABS_AUTOHIDE as usize)) != 0
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Switches the native Windows 11 taskbar auto-hide state once via `ABM_SETSTATE`.
/// Must only be called on startup hide or shutdown restore — never in a polling loop.
pub fn set_native_taskbar_autohide(enabled: bool) {
    info!(enabled, "updating native Windows taskbar auto-hide state");

    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::LPARAM;
        use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA};

        let hwnd = find_explorer_tray_wnd().unwrap_or_default();
        let mut abd = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: hwnd,
            lParam: LPARAM(if enabled { ABS_AUTOHIDE as isize } else { 0 }),
            ..Default::default()
        };
        let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

/// Expands every active monitor's desktop work area to the full monitor bounds so maximized
/// windows fill 100% of the screen without leaving an empty gap where the Windows taskbar was.
pub fn expand_work_area_to_fullscreen() {
    for [x, y, r, b, left, top, right, bottom] in snapshot_work_areas() {
        if [x, y, r, b] != [left, top, right, bottom] {
            set_work_area([x, y, r, b]);
        }
    }
}

fn set_work_area(bounds: [i32; 4]) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPIF_SENDCHANGE, SPI_SETWORKAREA,
        };
        let [left, top, right, bottom] = bounds;
        let mut rc = RECT { left, top, right, bottom };
        if let Err(err) = SystemParametersInfoW(
            SPI_SETWORKAREA, 0, Some((&mut rc as *mut RECT).cast()), SPIF_SENDCHANGE,
        ) {
            tracing::warn!(%err, ?bounds, "cannot update monitor work area");
        }
    }
    #[cfg(not(windows))]
    let _ = bounds;
}

/// Re-hides a resurrected native taskbar unless an invisible tray-wake currently owns it.
pub fn rehide_native_taskbar() -> bool {
    if !MANAGED.load(Ordering::Acquire) {
        return false;
    }
    let Ok(_lease) = SHELL_WAKE.try_lock() else {
        return false;
    };
    enforce_native_taskbar_hidden()
}

/// Checks if any primary or secondary Windows 11 taskbar became visible and re-hides it.
pub fn enforce_native_taskbar_hidden() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, IsWindowVisible, ShowWindow, SW_HIDE,
        };

        let mut rehidden = false;
        if let Some(primary) = find_explorer_tray_wnd() {
            if IsWindowVisible(primary).as_bool() {
                crate::sysinfo::conceal_tray_layer(primary);
                let _ = ShowWindow(primary, SW_HIDE);
                rehidden |= !IsWindowVisible(primary).as_bool();
            }
        }

        let mut seen = std::collections::HashSet::new();
        let mut cursor = None;
        while let Ok(secondary) =
            FindWindowExW(None, cursor, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            if !seen.insert(secondary.0) {
                break;
            }
            if IsWindowVisible(secondary).as_bool() {
                crate::sysinfo::conceal_tray_layer(secondary);
                let _ = ShowWindow(secondary, SW_HIDE);
                rehidden |= !IsWindowVisible(secondary).as_bool();
            }
            cursor = Some(secondary);
        }
        rehidden
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Shows or hides both primary and secondary Windows 11 taskbars.
pub fn set_native_taskbar_visible(visible: bool) {
    info!(visible, "updating native Windows taskbar visibility");

    #[cfg(windows)]
    unsafe {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, ShowWindow, SW_HIDE, SW_SHOW,
        };

        crate::sysinfo::set_tray_concealed(!visible);

        let apply = |hwnd: HWND| {
            if visible {
                let _ = ShowWindow(hwnd, SW_SHOW);
                // Also runs in dock-watchdog after a crash.
                crate::sysinfo::restore_tray_layer(hwnd);
            } else {
                crate::sysinfo::conceal_tray_layer(hwnd);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        };

        if let Some(primary) = find_explorer_tray_wnd() {
            apply(primary);
        }

        let mut seen = std::collections::HashSet::new();
        let mut cursor = None;
        while let Ok(secondary) =
            FindWindowExW(None, cursor, w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        {
            if !seen.insert(secondary.0) {
                break;
            }
            apply(secondary);
            cursor = Some(secondary);
        }
    }

    #[cfg(not(windows))]
    {
        let _ = visible;
    }
}

/// Returns `SPI_GETANIMATION.iMinAnimate` (`1` when minimize/restore animations are enabled).
pub fn minimize_animation() -> Option<i32> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETANIMATION};
        let mut info = AnimationInfo {
            cb_size: std::mem::size_of::<AnimationInfo>() as u32,
            min_animate: 0,
        };
        SystemParametersInfoW(
            SPI_GETANIMATION,
            info.cb_size,
            Some((&mut info as *mut AnimationInfo).cast()),
            Default::default(),
        )
        .ok()?;
        Some(info.min_animate)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Enables or disables native minimize/restore window animations.
pub fn set_minimize_animation(enabled: bool) {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPIF_SENDCHANGE, SPI_SETANIMATION,
        };
        let mut info = AnimationInfo {
            cb_size: std::mem::size_of::<AnimationInfo>() as u32,
            min_animate: i32::from(enabled),
        };
        if let Err(err) = SystemParametersInfoW(
            SPI_SETANIMATION,
            info.cb_size,
            Some((&mut info as *mut AnimationInfo).cast()),
            SPIF_SENDCHANGE,
        ) {
            tracing::warn!(%err, enabled, "cannot update minimize animation state");
        }
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
    }
}

#[repr(C)]
struct AnimationInfo {
    cb_size: u32,
    min_animate: i32,
}
