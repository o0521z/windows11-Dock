//! `dock-app` — Windows 11 native macOS-style Dock v1.0 entry point.
//!
//! Integrates:
//! - DirectComposition + Direct2D + DirectWrite 3-zone rendering & Separate Blocks mode
//! - WinRT SMTC live Now Playing metadata + CPU/RAM + Volume + Local Clock widgets
//! - High-DPI 256x256 Shell icons + GPU bitmap cache
//! - Event-driven `SetWinEventHook` window tracking + zero-copy DWM live thumbnails
//! - Native `Alt+Space` Quick Search launcher + `Ctrl+Alt+B` global toggle hotkey
//! - Multi-monitor cursor following with dynamic DXGI swapchain resize
//! - Crash-safe native taskbar hiding backed by standalone `dock-watchdog`

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use dock_core::{
    DockConfig, DockEvent, DockLayoutFrame, DockState, IconCache, MagnificationEngine, Widget,
    WidgetContext, WidgetRenderModel,
};
use dock_render::{create_renderer, FrameExtras};
use dock_widgets::create_widget;
use dock_win32::appbar::AppBarReservation;
use dock_win32::backdrop::DockBackdropWindow;
use dock_win32::clock_popup::ClockCalendarPopup;
use dock_win32::events::WinEventWatcher;
use dock_win32::icons::{extract_app_icon, extract_window_icon};
use dock_win32::ime_popup::ImeSwitcherPopup;
use dock_win32::launcher::QuickSearchPopup;
use dock_win32::media::MediaSessionMonitor;
use dock_win32::sysinfo::{local_clock_now, SystemSampler};
use dock_win32::systray::SystemTrayHost;
use dock_win32::taskbar::{self, TaskbarGuard};
use dock_win32::thumbnail::DwmThumbnailPreview;
use dock_win32::tooltip_popup::DockTooltipPopup;
use dock_win32::tracker::enumerate_user_windows;
use dock_win32::tray_popup::TrayDrawerPopup;
use dock_win32::window::{create_dock_window, DockWindowHandle, HitBounds};
use std::path::PathBuf;
use std::process::{Child, Command};
use tracing::{info, warn};

const DOCK_SURFACE_HEIGHT: i32 = 66;
const WAKE_SURFACE_WIDTH: i32 = 168;
const WAKE_SURFACE_HEIGHT: i32 = 24;
const ICON_EXTRACT_SIZE: i32 = 256;

#[cfg(any(windows, test))]
fn wheel_target(mut handles: Vec<u64>, active: u64, delta: i32) -> Option<u64> {
    handles.sort_unstable();
    handles.dedup();
    let count = handles.len();
    if count < 2 || delta == 0 {
        return None;
    }
    let index = match handles.iter().position(|&h| h == active) {
        Some(i) if delta > 0 => (i + 1) % count,
        Some(i) => (i + count - 1) % count,
        None if delta > 0 => 0,
        None => count - 1,
    };
    Some(handles[index])
}

#[test]
fn wheel_visits_all_windows_despite_z_order_changes() {
    assert_eq!(wheel_target(vec![1, 2, 3], 1, 120), Some(2));
    assert_eq!(wheel_target(vec![2, 1, 3], 2, 120), Some(3));
    assert_eq!(wheel_target(vec![3, 2, 1], 3, 120), Some(1));
    assert_eq!(wheel_target(vec![1, 3, 2], 1, -120), Some(3));
    assert_eq!(wheel_target(vec![1, 1], 1, 120), None);
    assert_eq!(wheel_target(vec![1, 2], 1, 0), None);
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let config_path = resolve_config_path();
    let crash_log_path = std::env::var_os("APPDATA")
        .filter(|root| !root.is_empty())
        .map(|root| PathBuf::from(root).join("Windows11Dock").join("crash.log"))
        .unwrap_or_else(|| config_path.with_file_name("crash.log"));
    install_panic_logger(crash_log_path.clone());
    dock_win32::install_crash_handler(crash_log_path);

    dock_win32::init_platform();
    let config = DockConfig::load_or_default(&config_path);
    info!(
        path = %config_path.display(),
        pinned = config.pinned_apps.len(),
        "loaded dock config"
    );

    // 1. Spawn watchdog BEFORE hiding the native taskbar; refuse to hide if watchdog failed.
    let (mut watchdog, mut taskbar_guard) = if config.dock.hide_native_taskbar {
        hide_with_watchdog()
    } else {
        (None, None)
    };

    // 2. Initialize Safe Rust state machine, icon cache, physics engine, and 3-zone widgets.
    let mut state = DockState::new(config);
    let mut icons = IconCache::new();
    let mut physics = MagnificationEngine::new(state.items.len());
    physics.set_hidden_progress(state.is_hidden());
    let mut left_widgets: Vec<Box<dyn Widget>> = state
        .config
        .widgets
        .left
        .iter()
        .filter_map(|id| create_widget(id))
        .collect();
    let mut right_widgets: Vec<Box<dyn Widget>> = state
        .config
        .widgets
        .right
        .iter()
        .filter_map(|id| create_widget(id))
        .collect();
    let mut sys_sampler = SystemSampler::new();
    let media_monitor = MediaSessionMonitor::start();

    // 3. Install real-time SetWinEventHook watcher, native SystemTrayHost, and 0ms popups.
    let watcher = WinEventWatcher::install();
    let tray_host = SystemTrayHost::start();
    if tray_host.is_none() {
        warn!("failed to start built-in SystemTrayHost; tray drawer unavailable");
    }
    let mut tray_drawer = match TrayDrawerPopup::new() {
        Ok(d) => Some(d),
        Err(err) => {
            warn!(%err, "failed to create built-in system tray drawer popup");
            None
        }
    };
    let mut clock_popup = match ClockCalendarPopup::new() {
        Ok(c) => Some(c),
        Err(err) => {
            warn!(%err, "failed to create built-in clock & calendar popup");
            None
        }
    };
    let mut ime_popup = ImeSwitcherPopup::new()
        .map_err(|err| warn!(%err,"failed to create built-in IME switcher popup"))
        .ok();
    let mut tooltip_popup = DockTooltipPopup::new()
        .map_err(|err| warn!(%err,"failed to create floating tooltip popup"))
        .ok();
    let mut preview = match DwmThumbnailPreview::new() {
        Ok(p) => Some(p),
        Err(err) => {
            warn!(%err, "failed to create DWM thumbnail preview popup");
            None
        }
    };
    let mut launcher = match QuickSearchPopup::new() {
        Ok(l) => Some(l),
        Err(err) => {
            warn!(%err, "failed to create Quick Search launcher popup");
            None
        }
    };
    let mut appbar = match AppBarReservation::new() {
        Ok(a) => Some(a),
        Err(err) => {
            warn!(%err, "failed to create AppBar work-area reservation");
            None
        }
    };
    let mut backdrop = match DockBackdropWindow::new() {
        Ok(b) => Some(b),
        Err(err) => {
            warn!(%err, "failed to create Windows 11 Acrylic backdrop layer");
            None
        }
    };

    let mut window = match create_dock_window(DOCK_SURFACE_HEIGHT) {
        Ok(w) => w,
        Err(err) => {
            warn!(%err, "failed to create native dock window");
            return;
        }
    };

    let mut renderer =
        match create_renderer(window.raw_hwnd, window.width as u32, window.height as u32) {
            Ok(r) => r,
            Err(err) => {
                warn!(%err, "failed to initialize GPU renderer");
                return;
            }
        };

    // Initial sync, telemetry sample, icon warm-up, and first frame.
    state.apply(DockEvent::WindowsSynced(enumerate_user_windows()));
    let initial_maximized = dock_win32::fullscreen::is_foreground_maximized(
        window.raw_hwnd,
        window.current_monitor_rect(),
    );
    state.apply(DockEvent::MaximizedChanged(initial_maximized));
    physics.set_hidden_progress(state.is_hidden());
    warm_icons(&state, &mut icons);
    let initial_ctx = WidgetContext {
        now_unix_secs: unix_now(),
        utc_offset_secs: 0,
        local_clock: local_clock_now(),
        ime_label: None,
        metrics: sys_sampler.sample(),
        now_playing: media_monitor.snapshot(),
    };
    for w in left_widgets.iter_mut().chain(right_widgets.iter_mut()) {
        let _ = w.update(&initial_ctx);
    }

    let left_models = collect_widget_models(&left_widgets);
    let right_models = collect_widget_models(&right_widgets);
    let (init_w, init_h, init_bottom) =
        desired_dock_surface_size(&state, &left_models, &right_models, false);
    if window.sync_compact_bounds(init_w, init_h, init_bottom) {
        if let Err(err) = renderer.resize(window.width as u32, window.height as u32) {
            warn!(%err, "failed to resize swapchain for initial compact dock bounds");
        }
    }
    let mut surface_dock_cfg = state.config.dock.clone();
    surface_dock_cfg.bottom_margin = 2.;
    let initial_frame = physics.step_three_zone(
        &left_models,
        state.items.len(),
        &right_models,
        None,
        window.width as f32,
        window.height as f32,
        0.016,
        &surface_dock_cfg,
        &state.config.magnification,
    );
    update_hit_bounds(
        &window,
        &state,
        &initial_frame,
        state.config.dock.icon_size * state.config.magnification.max_scale,
    );
    sync_backdrop(&window, &state, &initial_frame, &mut backdrop);
    sync_appbar(
        taskbar_guard.is_some(),
        &window,
        &state,
        &initial_frame,
        &mut appbar,
    );
    if let Err(err) = renderer.render_frame(
        &initial_frame,
        &state.items,
        &icons,
        &effective_appearance(&state.config.appearance, backdrop.is_some()),
        state.config.dock.corner_radius,
        FrameExtras {
            show_wake_pill: state.is_wake_pill_mode(),
            wake_pill_hovered: state.wake_pill_hovered,
            show_tooltip: false,
            ..Default::default()
        },
    ) {
        warn!(%err, "initial render failed");
    }

    info!(
        version = env!("CARGO_PKG_VERSION"),
        width = window.width,
        height = window.height,
        left_widgets = left_widgets.len(),
        right_widgets = right_widgets.len(),
        "Windows 11 Dock initialized"
    );

    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_event_loop(
            &mut window,
            &watcher,
            &tray_host,
            &mut tray_drawer,
            &mut clock_popup,
            &mut ime_popup,
            &mut tooltip_popup,
            &mut preview,
            &mut launcher,
            &mut appbar,
            &mut backdrop,
            &media_monitor,
            &mut watchdog,
            &mut taskbar_guard,
            &mut sys_sampler,
            &mut state,
            &mut icons,
            &mut physics,
            &mut left_widgets,
            &mut right_widgets,
            renderer,
            initial_frame,
            &config_path,
        );
    }));
    drop(tooltip_popup);
    drop(ime_popup);
    drop(clock_popup);
    drop(tray_drawer);
    drop(tray_host);
    drop(appbar);
    drop(taskbar_guard);
    stop_watchdog(&mut watchdog);
}

fn desired_dock_surface_size(
    state: &DockState,
    left_models: &[WidgetRenderModel],
    right_models: &[WidgetRenderModel],
    expand_for_mag: bool,
) -> (i32, i32, i32) {
    if state.is_wake_pill_mode() {
        return (WAKE_SURFACE_WIDTH, WAKE_SURFACE_HEIGHT, 0);
    }
    let dock_cfg = &state.config.dock;
    let spacing = dock_cfg.icon_spacing;
    let zone_width = |ws: &[WidgetRenderModel]| -> f32 {
        if ws.is_empty() {
            0.0
        } else {
            ws.iter().map(|w| w.preferred_width).sum::<f32>()
                + (ws.len().saturating_sub(1)) as f32 * spacing
        }
    };
    let left_w = zone_width(left_models);
    let right_w = zone_width(right_models);
    let item_count = state.items.len();
    let icons_w = if item_count == 0 {
        0.0
    } else {
        item_count as f32 * dock_cfg.icon_size + (item_count - 1) as f32 * spacing
    };
    let div_gap = 16.0_f32;
    let left_div = if left_w > 0.0 && (icons_w > 0.0 || right_w > 0.0) {
        div_gap
    } else {
        0.0
    };
    let right_div = if right_w > 0.0 && icons_w > 0.0 {
        div_gap
    } else {
        0.0
    };
    // Keep horizontal window bounds tightly hugging the floating dock capsule + magnification slack.
    let mag_slack = if expand_for_mag && item_count > 0 && state.config.magnification.enabled {
        // Bound the sum of Gaussian scale increments independently of pointer position.
        let stride = (dock_cfg.icon_size + spacing).max(1.0);
        let affected = (1.0 + 2.507 * state.config.magnification.sigma.max(1.0) / stride)
            .min(item_count as f32);
        6.0 + (state.config.magnification.max_scale - 1.0).max(0.0)
            * dock_cfg.icon_size
            * affected
            * 1.05
    } else {
        4.0
    };
    let w =
        (left_w + left_div + icons_w + right_div + right_w + dock_cfg.padding_x * 2.0 + mag_slack)
            .ceil() as i32;
    let base_h = (dock_cfg.icon_size + dock_cfg.padding_y * 2. + 4.).ceil() as i32;
    let h = if expand_for_mag && item_count > 0 && state.config.magnification.enabled {
        base_h.max(
            (dock_cfg.icon_size * state.config.magnification.max_scale.max(1.)
                + dock_cfg.padding_y
                + 8.)
                .ceil() as i32,
        )
    } else {
        base_h
    };
    (
        w.max(180),
        h.max(DOCK_SURFACE_HEIGHT),
        dock_cfg.bottom_margin.max(0.).round() as i32,
    )
}
#[test]
fn compact_surface_hugs_capsule_at_rest_and_fits_wake_hit() {
    let mut state = DockState::new(DockConfig::default());
    for i in 0..8 {
        state.apply(DockEvent::PinDroppedFile {
            path: format!("app{i}.exe"),
        });
    }
    let (w_rest, h_rest, off_rest) = desired_dock_surface_size(&state, &[], &[], false);
    let (w_mag, h_mag, _) = desired_dock_surface_size(&state, &[], &[], true);
    assert_eq!(h_rest, 66);
    assert_eq!(off_rest, 8);
    assert!(w_mag >= w_rest);
    assert!(h_mag >= h_rest);
    let mut engine = MagnificationEngine::new(8);
    let mut surface_cfg = state.config.dock.clone();
    surface_cfg.bottom_margin = 2.;
    for _ in 0..90 {
        let frame = engine.step(
            8,
            Some(w_mag as f32 / 2.),
            w_mag as f32,
            h_mag as f32,
            0.016,
            &surface_cfg,
            &state.config.magnification,
        );
        assert!(frame.dock_left >= 0.);
    }
    state.apply(DockEvent::MaximizedChanged(true));
    assert_eq!(
        desired_dock_surface_size(&state, &[], &[], false),
        (168, 24, 0)
    );
    let frame = engine.step(
        8,
        None,
        168.,
        24.,
        0.016,
        &surface_cfg,
        &state.config.magnification,
    );
    let hit = frame.wake_hit;
    let bounds = HitBounds {
        left: hit.left,
        top: hit.top,
        right: hit.left + hit.width,
        bottom: hit.top + hit.height,
    };
    for (x, y) in [(84., 23.), (5., 22.), (84., 12.)] {
        assert_eq!(
            bounds.contains(x, y),
            MagnificationEngine::hit_test_wake_pill(&frame, x, y)
        );
    }
    assert!(in_dock_zone(&frame, (-960, -1), (-1044, -24), 24., 0.));
}

fn effective_appearance(
    configured: &dock_core::AppearanceConfig,
    available: bool,
) -> dock_core::AppearanceConfig {
    let mut appearance = configured.clone();
    appearance.acrylic_backdrop &= available;
    appearance
}

fn sync_backdrop(
    window: &DockWindowHandle,
    state: &DockState,
    frame: &DockLayoutFrame,
    backdrop: &mut Option<DockBackdropWindow>,
) {
    let Some(bd) = backdrop.as_mut() else {
        return;
    };
    let should_show = state.config.appearance.acrylic_backdrop
        && state.config.appearance.theme.is_glass()
        && !state.config.appearance.separate_blocks
        && !state.is_hidden();

    if should_show {
        let (sx, sy) = window.client_to_screen(frame.dock_left, frame.dock_top);
        bd.sync(
            window.raw_hwnd,
            sx,
            sy,
            frame.dock_width.round() as i32,
            frame.dock_height.round() as i32,
            state.config.appearance.theme.is_dark(),
        );
    } else {
        bd.hide();
    }
}

fn sync_appbar(
    replacing_taskbar: bool,
    window: &DockWindowHandle,
    state: &DockState,
    frame: &DockLayoutFrame,
    appbar: &mut Option<AppBarReservation>,
) {
    let Some(ab) = appbar.as_mut() else {
        return;
    };
    let should_reserve = replacing_taskbar
        && state.config.dock.reserve_work_area
        && !state.config.dock.auto_hide
        && !state.is_hidden();
    if should_reserve {
        let reserve_h = (frame.dock_height + state.config.dock.bottom_margin).round() as i32;
        ab.reserve_bottom(window.current_monitor_rect(), reserve_h);
    } else {
        ab.release();
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn warm_icons(state: &DockState, icons: &mut IconCache) {
    for item in &state.items {
        if icons.get(&item.executable).is_some() {
            continue;
        }
        if !icons.contains_key(&item.executable) {
            let bmp = (!item.executable.starts_with("pid:"))
                .then(|| extract_app_icon(&item.executable, ICON_EXTRACT_SIZE))
                .flatten()
                .or_else(|| {
                    item.windows
                        .first()
                        .and_then(|w| extract_window_icon(w.hwnd, ICON_EXTRACT_SIZE))
                });
            icons.insert(item.executable.clone(), bmp);
        } else if let Some(win) = item.windows.first() {
            // Retry via HICON once a previously unextracted pinned app starts running.
            if let Some(bmp) = extract_window_icon(win.hwnd, ICON_EXTRACT_SIZE) {
                icons.insert(item.executable.clone(), Some(bmp));
            }
        }
    }
}

fn collect_widget_models(widgets: &[Box<dyn Widget>]) -> Vec<WidgetRenderModel> {
    widgets.iter().map(|w| w.render_model()).collect()
}

fn update_hit_bounds(
    window: &DockWindowHandle,
    state: &DockState,
    frame: &DockLayoutFrame,
    max_icon_height: f32,
) {
    if state.is_wake_pill_mode() {
        let h = frame.wake_hit;
        window.set_hit_bounds(HitBounds {
            left: h.left,
            top: h.top,
            right: h.left + h.width,
            bottom: h.top + h.height,
        });
        return;
    }

    if state.is_hidden() {
        window.set_hit_bounds(HitBounds {
            left: 1.0,
            top: 1.0,
            right: 0.0,
            bottom: 0.0,
        });
        return;
    }

    let surface_h = window.height as f32;
    let resting_top =
        (surface_h - frame.dock_height - state.config.dock.bottom_margin - 20.0).max(0.0);
    let active_top = (frame.dock_top + frame.dock_height - max_icon_height - 16.0)
        .min(frame.dock_top)
        .min(resting_top);
    window.set_hit_bounds(HitBounds {
        left: (frame.dock_left - 8.0).min(frame.wake_hit.left),
        top: active_top.max(0.0),
        right: (frame.dock_left + frame.dock_width + 8.0)
            .max(frame.wake_hit.left + frame.wake_hit.width),
        bottom: (frame.dock_top + frame.dock_height + 16.0).max(surface_h),
    });
}

#[cfg(any(windows, test))]
fn in_dock_zone(
    last_frame: &DockLayoutFrame,
    (sx, sy): (i32, i32),
    origin: (i32, i32),
    surface_height: f32,
    bottom_margin: f32,
) -> bool {
    let cx = sx.saturating_sub(origin.0) as f32;
    let cy = sy.saturating_sub(origin.1) as f32;
    let dock_left = last_frame.dock_left.min(last_frame.wake_hit.left) - 28.0;
    let dock_right = (last_frame.dock_left + last_frame.dock_width)
        .max(last_frame.wake_hit.left + last_frame.wake_hit.width)
        + 28.0;
    let resting_top = (surface_height - last_frame.dock_height - bottom_margin - 44.0).max(0.0);
    let dock_top = (last_frame.dock_top - 44.0).min(resting_top).max(0.0);
    let dock_bottom = surface_height + bottom_margin.max(0.0);
    cx >= dock_left && cx <= dock_right && cy >= dock_top && cy < dock_bottom
}

#[test]
fn wake_zone_includes_slide_and_excludes_browser_on_negative_monitor() {
    let cfg = DockConfig::default();
    let mut engine = MagnificationEngine::new(0);
    engine.set_hidden_progress(true);
    let frame = engine.step(0, None, 1920.0, 164.0, 0.05, &cfg.dock, &cfg.magnification);
    let inside = |p| in_dock_zone(&frame, p, (-1920, -164), 164.0, 0.0);
    // The gap under the floating host must bridge the wake bar to the capsule.
    let gap = |p| in_dock_zone(&frame, p, (-1920, -74), 66., 8.);
    assert!(gap((-960, -1)));
    assert!(!gap((-960, 0)));
    assert!(inside((-960, -1)));
    assert!(inside((-960, -65)));
    assert!(!inside((-960, -180)));
    assert!(!inside((-960, 0)));
    assert!(!inside((i32::MAX, -1)));
}

#[allow(clippy::too_many_arguments)]
fn run_event_loop(
    window: &mut DockWindowHandle,
    watcher: &WinEventWatcher,
    tray_host: &Option<SystemTrayHost>,
    tray_drawer: &mut Option<TrayDrawerPopup>,
    clock_popup: &mut Option<ClockCalendarPopup>,
    ime_popup: &mut Option<ImeSwitcherPopup>,
    tooltip_popup: &mut Option<DockTooltipPopup>,
    preview: &mut Option<DwmThumbnailPreview>,
    launcher: &mut Option<QuickSearchPopup>,
    appbar: &mut Option<AppBarReservation>,
    backdrop: &mut Option<DockBackdropWindow>,
    media_monitor: &MediaSessionMonitor,
    watchdog: &mut Option<Child>,
    taskbar_guard: &mut Option<TaskbarGuard>,
    sys_sampler: &mut SystemSampler,
    state: &mut DockState,
    icons: &mut IconCache,
    physics: &mut MagnificationEngine,
    left_widgets: &mut [Box<dyn Widget>],
    right_widgets: &mut [Box<dyn Widget>],
    renderer: Box<dyn dock_render::DockRenderer>,
    last_frame: DockLayoutFrame,
    config_path: &PathBuf,
) {
    #[cfg(windows)]
    {
        use dock_core::{
            search_spotlight, ContextMenuAction, MultiMonitorMode, PinnedAppConfig, SearchCategory,
            SearchIndex, SearchResult, SearchResultKind,
        };
        use dock_win32::fullscreen::{is_foreground_maximized, is_fullscreen_app_active};
        use dock_win32::launcher::{
            copy_text_to_clipboard, scan_spotlight_index, LauncherEvent, LauncherKeyOutcome,
        };
        use dock_win32::menu::{close_window, show_dock_context_menu, DockMenuFlags};
        use dock_win32::sysinfo::{
            cursor_pos, is_cursor_at_bottom_edge, lock_workstation, monitor_at_cursor,
            open_winx_menu, set_start_with_windows,
        };
        use dock_win32::window::WindowUiEvent;
        use dock_win32::{launch_or_activate, toggle_or_launch_app};
        use std::time::{Duration, Instant};
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE, WM_QUIT,
        };

        let (ime_tx, ime_rx) = std::sync::mpsc::sync_channel(1);
        if left_widgets
            .iter()
            .chain(right_widgets.iter())
            .any(|w| w.id() == "ime")
        {
            let dock = window.raw_hwnd;
            let _ = std::thread::Builder::new()
                .name("dock-ime".into())
                .spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| loop {
                        let label = dock_win32::sysinfo::current_input_method_label(dock);
                        if ime_tx.send(label).is_err() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }));
                });
        }

        let (index_tx, index_rx) = std::sync::mpsc::sync_channel::<SearchIndex>(1);
        let _ = std::thread::Builder::new()
            .name("dock-spotlight-index".into())
            .spawn(move || {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = index_tx.send(scan_spotlight_index());
                }));
            });
        let mut spotlight_index = SearchIndex::default();
        let mut current_search_query = String::new();
        let mut current_search_category = SearchCategory::All;
        let mut last_frame = last_frame;
        let mut last_tick = Instant::now();
        let mut last_slow_poll = Instant::now();
        let mut last_edge_poll = Instant::now();
        let mut pending_window_resync: Option<Instant> = None;
        let mut pending_window_resync_late: Option<Instant> = None;
        let mut pending_wake = None;
        let mut pressed_icon = false;
        let mut pressed_widget = None;
        let mut pressed_wake = false;
        let mut preview_due: Option<Instant> = None;
        let mut preview_visible = false;
        let mut retry_frame = false;
        let mut renderer = renderer;
        let mut failed_frames = 0u32;
        let mut needs_redraw = true;
        let mut current_search_results: Vec<SearchResult> = Vec::new();

        let mut pending_launcher_events: Vec<LauncherEvent> = Vec::new();

        loop {
            let mut launcher_input = false;
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        return;
                    }
                    if let Some(l) = launcher.as_mut() {
                        match l.handle_key_message(msg.hwnd, msg.message, msg.wParam) {
                            LauncherKeyOutcome::Consumed => continue,
                            LauncherKeyOutcome::Event(ev) => {
                                pending_launcher_events.push(ev);
                                launcher_input = true;
                                break;
                            }
                            LauncherKeyOutcome::PassThrough => {}
                        }
                    }
                    let _ = TranslateMessage(&msg);
                    let _ = DispatchMessageW(&msg);
                    // Apply a query change before interpreting the next selection.
                    if let Some(l) = launcher.as_ref().filter(|l| l.is_visible()) {
                        pending_launcher_events.extend(l.poll_events());
                        if !pending_launcher_events.is_empty() {
                            launcher_input = true;
                            break;
                        }
                    }
                }
            }

            if let Ok(Some(label)) = ime_rx.try_recv() {
                let ctx = WidgetContext {
                    ime_label: Some(label),
                    ..Default::default()
                };
                for widget in left_widgets
                    .iter_mut()
                    .chain(right_widgets.iter_mut())
                    .filter(|w| w.id() == "ime")
                {
                    needs_redraw |= widget.update(&ctx);
                }
            }

            // 1. Drain Dock UI events from `wnd_proc`.
            for ev in window.poll_events() {
                if matches!(
                    &ev,
                    WindowUiEvent::LeftDown { .. }
                        | WindowUiEvent::MiddleClick { .. }
                        | WindowUiEvent::MouseWheel { .. }
                        | WindowUiEvent::QuickSearchHotkey
                        | WindowUiEvent::FilesDropped(_)
                        | WindowUiEvent::ToggleDockHotkey
                ) {
                    pending_wake = None;
                    state.hover_preview = None;
                    preview_due = None;
                    preview_visible = false;
                    if let Some(p) = preview.as_mut() {
                        p.hide();
                    }
                    needs_redraw = true;
                }
                match ev {
                    WindowUiEvent::PointerMoved { x, y } => {
                        if state.is_wake_pill_mode() {
                            let hit = MagnificationEngine::hit_test_wake_pill(&last_frame, x, y);
                            if state.wake_pill_hovered != hit {
                                state.wake_pill_hovered = hit;
                                needs_redraw = true;
                            }
                            continue;
                        }

                        if state.apply(DockEvent::PointerMoved { x, y }) {
                            needs_redraw = true;
                        }

                        if let Some(drag) = state.drag {
                            if drag.is_dragging {
                                let pinned_count = state.pinned_count();
                                let (range_start, range_end) = if drag.item_index < pinned_count {
                                    (0, pinned_count)
                                } else {
                                    (pinned_count, state.items.len())
                                };
                                if let Some(target_idx) = MagnificationEngine::nearest_slot_in_range(
                                    &last_frame,
                                    x,
                                    range_start,
                                    range_end,
                                ) {
                                    if state.apply(DockEvent::ReorderPinned {
                                        from: drag.item_index,
                                        to: target_idx,
                                    }) {
                                        needs_redraw = true;
                                    }
                                }
                            }
                        } else {
                            let hovered = MagnificationEngine::hit_test(&last_frame, x, y);
                            let (ax, ay) = hovered
                                .and_then(|i| last_frame.items.get(i))
                                .map(|slot| (slot.center_x, slot.bottom_y - slot.size))
                                .unwrap_or((x, y));
                            if state.apply(DockEvent::HoveredItemChanged {
                                item_index: hovered,
                                anchor_x: ax,
                                anchor_y: ay,
                            }) {
                                if let Some(p) = preview.as_mut() {
                                    p.hide();
                                }
                                preview_visible = false;
                                preview_due = state
                                    .hover_preview
                                    .as_ref()
                                    .map(|_| Instant::now() + Duration::from_millis(180));
                                needs_redraw = true;
                            }
                            let hovered_widget =
                                MagnificationEngine::hit_test_widget(&last_frame, x, y)
                                    .map(|w| w.model.widget_id.clone());
                            if state.apply(DockEvent::HoveredWidgetChanged(hovered_widget)) {
                                needs_redraw = true;
                            }
                        }
                    }
                    WindowUiEvent::PointerLeft => {
                        // Ignore synthetic leave messages while the wake animation changes hit bounds.
                        if state.wake_revealed
                            && state.drag.is_none()
                            && cursor_pos().is_some_and(|pos| {
                                in_dock_zone(
                                    &last_frame,
                                    pos,
                                    (window.origin_x, window.origin_y),
                                    window.height as f32,
                                    state.config.dock.bottom_margin,
                                )
                            })
                        {
                            continue;
                        }
                        if state
                            .drag
                            .is_some_and(|d| d.is_dragging && d.item_index < state.pinned_count())
                        {
                            let _ = state.config.save_to_path(config_path);
                        }
                        if state.apply(DockEvent::PointerLeft) {
                            physics.set_hidden_progress(state.is_hidden());
                            if let Some(p) = preview.as_mut() {
                                p.hide();
                            }
                            needs_redraw = true;
                        }
                    }
                    WindowUiEvent::LeftDown { x, y } => {
                        pressed_icon = false;
                        pressed_widget = MagnificationEngine::hit_test_widget(&last_frame, x, y)
                            .map(|w| w.model.widget_id.clone());
                        if pressed_widget.as_deref() != Some("ime") {
                            if let Some(im) = ime_popup.as_mut() {
                                im.hide();
                            }
                        }
                        if pressed_widget.as_deref() != Some("search") {
                            if let Some(l) = launcher.as_mut().filter(|l| l.is_visible()) {
                                l.hide();
                            }
                        }
                        if pressed_widget.as_deref() != Some("clock") {
                            if let Some(c) = clock_popup.as_mut() {
                                c.hide();
                            }
                        }
                        if pressed_widget.as_deref() != Some("tray") {
                            if let Some(d) = tray_drawer.as_mut() {
                                d.hide();
                            }
                        }
                        pressed_wake = state.is_wake_pill_mode()
                            && MagnificationEngine::hit_test_wake_pill(&last_frame, x, y);
                        if state.is_wake_pill_mode() {
                            continue;
                        }
                        if let Some(idx) = MagnificationEngine::hit_test(&last_frame, x, y) {
                            pressed_icon = true;
                            state.apply(DockEvent::PointerDown { item_index: idx, x });
                        }
                    }
                    WindowUiEvent::LeftUp { x, y } => {
                        let widget_down = pressed_widget.take();
                        let wake_down = std::mem::take(&mut pressed_wake);
                        let icon_down = std::mem::take(&mut pressed_icon);
                        if icon_down && state.drag.is_none() {
                            continue;
                        }
                        if state.is_wake_pill_mode() {
                            if wake_down
                                && MagnificationEngine::hit_test_wake_pill(&last_frame, x, y)
                                && state.apply(DockEvent::WakeBarClicked)
                            {
                                physics.set_hidden_progress(state.is_hidden());
                                needs_redraw = true;
                            }
                            continue;
                        }
                        let pressed = state.drag;
                        let was_dragging = state.drag.map(|d| d.is_dragging).unwrap_or(false);
                        let _ = state.apply(DockEvent::PointerUp);
                        let released = MagnificationEngine::hit_test(&last_frame, x, y);
                        if !was_dragging && pressed.map(|d| d.item_index) != released {
                            continue;
                        }
                        if was_dragging {
                            if pressed.is_some_and(|d| d.item_index < state.pinned_count()) {
                                let _ = state.config.save_to_path(config_path);
                            }
                            needs_redraw = true;
                        } else if let Some(idx) = MagnificationEngine::hit_test(&last_frame, x, y) {
                            if let Some(item) = state.items.get(idx) {
                                let hwnds: Vec<u64> = item
                                    .windows
                                    .iter()
                                    .filter(|w| {
                                        dock_win32::window_matches_process(w.hwnd, w.process_id)
                                    })
                                    .map(|w| w.hwnd)
                                    .collect();
                                // A stale dynamic item must never relaunch a closed app.
                                if hwnds.is_empty() && !item.pinned {
                                    pending_window_resync = Some(Instant::now());
                                    continue;
                                }
                                pending_wake = None;
                                if hwnds.is_empty() {
                                    physics.trigger_bounce(idx);
                                    needs_redraw = true;
                                }
                                let pids: Vec<_> = item
                                    .windows
                                    .iter()
                                    .filter(|w| hwnds.contains(&w.hwnd))
                                    .map(|w| w.process_id)
                                    .collect();
                                let (sx, sy) = window.client_to_screen(x, y);
                                // A tray-only pinned app may silently accept a second launch.
                                let wake =
                                    || tray_host.as_ref()?.find_for_app(&pids, &item.executable);
                                if hwnds.is_empty()
                                    && wake().is_some_and(|entry| {
                                        dock_win32::systray::dispatch_tray_click(
                                            &entry,
                                            dock_win32::systray::TrayClickKind::LeftClick,
                                            sx,
                                            sy,
                                        )
                                    })
                                {
                                    pending_window_resync =
                                        Some(Instant::now() + Duration::from_millis(120));
                                    continue;
                                }
                                if let Err(err) = toggle_or_launch_app(&item.executable, &hwnds) {
                                    if let Some(entry) = (!hwnds.is_empty()).then(wake).flatten() {
                                        // Give asynchronous window switches time to settle.
                                        pending_wake = Some((
                                            Instant::now() + Duration::from_millis(150),
                                            unsafe {
                                                windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow()
                                            },
                                            entry,
                                            item.executable.clone(),
                                            pids,
                                            sx,
                                            sy,
                                        ));
                                    } else {
                                        warn!(app = %item.name, %err, "toggle/launch failed");
                                    }
                                }
                                let due = Instant::now() + Duration::from_millis(120);
                                pending_window_resync =
                                    Some(pending_window_resync.unwrap_or(due).min(due));
                            }
                            // Keep magnification on the clicked icon; do not reopen the preview.
                            state.hovered_item = Some(idx);
                            state.hover_preview = None;
                        } else if let Some(hit_w) =
                            MagnificationEngine::hit_test_widget(&last_frame, x, y)
                        {
                            let wid = hit_w.model.widget_id.clone();
                            let anchor =
                                window.client_to_screen(hit_w.left + hit_w.width * 0.5, hit_w.top);
                            if widget_down.as_ref() != Some(&wid) || state.is_hidden() || wake_down
                            {
                                continue;
                            }
                            let _ = state.apply(DockEvent::HoveredWidgetChanged(None));
                            if let Some(t) = tooltip_popup.as_mut() {
                                t.hide();
                            }
                            for w in left_widgets.iter_mut().chain(right_widgets.iter_mut()) {
                                if w.id() == wid {
                                    let action = w.on_click();
                                    if matches!(action, dock_core::WidgetAction::OpenWindowsSearch)
                                    {
                                        if let Some(t) = tooltip_popup.as_mut() {
                                            t.hide();
                                        }
                                        if let Some(i) = ime_popup.as_mut() {
                                            i.hide();
                                        }
                                        if let Some(d) = tray_drawer.as_mut() {
                                            d.hide();
                                        }
                                        if let Some(c) = clock_popup.as_mut() {
                                            c.hide();
                                        }
                                        if let Some(l) = launcher.as_mut() {
                                            if l.is_visible() {
                                                l.hide();
                                            } else {
                                                if let Some(p) = preview.as_mut() {
                                                    p.hide();
                                                }
                                                current_search_query.clear();
                                                current_search_category = SearchCategory::All;
                                                current_search_results = search_spotlight(
                                                    "",
                                                    current_search_category,
                                                    state,
                                                    &spotlight_index,
                                                    7,
                                                );
                                                l.set_results(&current_search_results);
                                                let mon =
                                                    monitor_at_cursor().unwrap_or_else(|| {
                                                        window.current_monitor_rect()
                                                    });
                                                l.show(
                                                    mon,
                                                    state.config.appearance.theme.is_dark(),
                                                );
                                            }
                                        }
                                    } else {
                                        execute_widget_action(
                                            action,
                                            window.raw_hwnd,
                                            anchor,
                                            window.current_monitor_rect(),
                                            state,
                                            tray_host,
                                            tray_drawer,
                                            clock_popup,
                                            ime_popup,
                                            launcher,
                                        );
                                    }
                                    needs_redraw = true;
                                    break;
                                }
                            }
                        }
                    }
                    WindowUiEvent::MiddleClick { x, y } => {
                        if state.is_hidden() || state.drag.is_some() {
                            continue;
                        }
                        // MyDockFinder-style middle click on a Dock icon launches a new app instance.
                        if let Some(idx) = MagnificationEngine::hit_test(&last_frame, x, y) {
                            if let Some(item) = state.items.get(idx) {
                                if !item.executable.trim().is_empty()
                                    && !item.executable.starts_with("pid:")
                                {
                                    physics.trigger_bounce(idx);
                                    needs_redraw = true;
                                    if let Err(err) = launch_or_activate(&item.executable, None) {
                                        warn!(app = %item.name, %err, "middle-click launch failed");
                                    }
                                }
                            }
                        }
                    }
                    WindowUiEvent::MouseWheel { x, y, delta } => {
                        if state.is_hidden() || state.drag.is_some() || delta == 0 {
                            continue;
                        }
                        if let Some(idx) = MagnificationEngine::hit_test(&last_frame, x, y) {
                            // Scrolling over a multi-window running app icon cycles between its windows.
                            if let Some(item) = state.items.get(idx) {
                                if item.windows.len() > 1 {
                                    let handles = item
                                        .windows
                                        .iter()
                                        .filter(|w| {
                                            dock_win32::window_matches_process(w.hwnd, w.process_id)
                                        })
                                        .map(|w| w.hwnd)
                                        .collect();
                                    let active = unsafe {
                                        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as u64
                                    };
                                    if let Some(target) = wheel_target(handles, active, delta) {
                                        let _ = launch_or_activate(&item.executable, Some(target));
                                        pending_window_resync = Some(Instant::now());
                                    }
                                    continue;
                                }
                            }
                        }
                        if let Some(hit_w) = MagnificationEngine::hit_test_widget(&last_frame, x, y)
                        {
                            let wid = hit_w.model.widget_id.clone();
                            let anchor =
                                window.client_to_screen(hit_w.left + hit_w.width * 0.5, hit_w.top);
                            for w in left_widgets.iter_mut().chain(right_widgets.iter_mut()) {
                                if w.id() == wid {
                                    execute_widget_action(
                                        w.on_scroll(delta),
                                        window.raw_hwnd,
                                        anchor,
                                        window.current_monitor_rect(),
                                        state,
                                        tray_host,
                                        tray_drawer,
                                        clock_popup,
                                        ime_popup,
                                        launcher,
                                    );
                                    needs_redraw = true;
                                    break;
                                }
                            }
                        }
                    }
                    WindowUiEvent::FilesDropped(paths) => {
                        let mut pinned_any = false;
                        for path in paths {
                            if state.apply(DockEvent::PinDroppedFile { path }) {
                                pinned_any = true;
                            }
                        }
                        if pinned_any {
                            warm_icons(state, icons);
                            let _ = state.config.save_to_path(config_path);
                            needs_redraw = true;
                        }
                    }
                    WindowUiEvent::ToggleDockHotkey => {
                        if let Some(l) = launcher.as_mut() {
                            l.hide();
                        }
                        if let Some(t) = tooltip_popup.as_mut() {
                            t.hide();
                        }
                        if let Some(i) = ime_popup.as_mut() {
                            i.hide();
                        }
                        if let Some(d) = tray_drawer.as_mut() {
                            d.hide();
                        }
                        if let Some(c) = clock_popup.as_mut() {
                            c.hide();
                        }
                        if state.apply(DockEvent::ToggleManualHide) {
                            physics.set_hidden_progress(state.is_hidden());
                            if state.is_hidden() {
                                if let Some(p) = preview.as_mut() {
                                    p.hide();
                                }
                            }
                            needs_redraw = true;
                        }
                    }
                    WindowUiEvent::QuickSearchHotkey => {
                        if let Some(t) = tooltip_popup.as_mut() {
                            t.hide();
                        }
                        if let Some(i) = ime_popup.as_mut() {
                            i.hide();
                        }
                        if let Some(d) = tray_drawer.as_mut() {
                            d.hide();
                        }
                        if let Some(c) = clock_popup.as_mut() {
                            c.hide();
                        }
                        if let Some(l) = launcher.as_mut() {
                            if l.is_visible() {
                                l.hide();
                            } else {
                                if let Some(p) = preview.as_mut() {
                                    p.hide();
                                }
                                current_search_query.clear();
                                current_search_category = SearchCategory::All;
                                current_search_results = search_spotlight(
                                    "",
                                    current_search_category,
                                    state,
                                    &spotlight_index,
                                    7,
                                );
                                l.set_results(&current_search_results);
                                let mon = monitor_at_cursor()
                                    .unwrap_or_else(|| window.current_monitor_rect());
                                l.show(mon, state.config.appearance.theme.is_dark());
                            }
                        }
                    }
                    WindowUiEvent::RightClick {
                        x,
                        y,
                        screen_x,
                        screen_y,
                    } => {
                        preview_due = None;
                        preview_visible = false;
                        if let Some(p) = preview.as_mut() {
                            p.hide();
                        }
                        if let Some(d) = tray_drawer.as_mut() {
                            d.hide();
                        }
                        if let Some(c) = clock_popup.as_mut() {
                            c.hide();
                        }
                        if let Some(t) = tooltip_popup.as_mut() {
                            t.hide();
                        }
                        if let Some(i) = ime_popup.as_mut() {
                            i.hide();
                        }
                        // Clear hover tooltips and repaint once before the blocking Win32 popup menu
                        // so no black tooltip pill lingers behind the menu.
                        let _ = state.apply(DockEvent::HoveredWidgetChanged(None));
                        let _ = state.apply(DockEvent::HoveredItemChanged {
                            item_index: None,
                            anchor_x: x,
                            anchor_y: y,
                        });
                        let _ = renderer.render_frame(
                            &last_frame,
                            &state.items,
                            icons,
                            &effective_appearance(&state.config.appearance, backdrop.is_some()),
                            state.config.dock.corner_radius,
                            FrameExtras {
                                hovered_item: None,
                                hovered_widget: None,
                                dragged_item: None,
                                show_tooltip: false,
                                show_wake_pill: state.is_wake_pill_mode(),
                                wake_pill_hovered: false,
                            },
                        );
                        // Right-clicking the Windows Start button opens Windows 11's native Win+X
                        // Quick Link Menu instead of Dock settings.
                        if !state.is_wake_pill_mode()
                            && MagnificationEngine::hit_test_widget(&last_frame, x, y)
                                .is_some_and(|w| w.model.widget_id == "start")
                        {
                            open_winx_menu();
                            continue;
                        }
                        let hit_item = if state.is_wake_pill_mode() {
                            None
                        } else {
                            MagnificationEngine::hit_test(&last_frame, x, y)
                                .and_then(|idx| state.items.get(idx).cloned())
                        };
                        let item_ctx = hit_item.as_ref().map(|it| {
                            (
                                it.pinned,
                                it.is_running(),
                                !it.executable.starts_with("pid:"),
                            )
                        });
                        let menu_flags = DockMenuFlags {
                            only_show_minimized: state.config.dock.only_show_minimized,
                            hide_on_maximized: state.config.dock.hide_on_maximized,
                            separate_blocks: state.config.appearance.separate_blocks,
                            auto_hide: state.config.dock.auto_hide,
                            hide_native_taskbar: taskbar_guard.is_some(),
                            start_with_windows: state.config.dock.start_with_windows,
                        };
                        if let Some(action) = show_dock_context_menu(
                            window.raw_hwnd,
                            screen_x,
                            screen_y,
                            item_ctx,
                            menu_flags,
                        ) {
                            match action {
                                ContextMenuAction::OpenOrFocus => {
                                    if let Some(item) = hit_item {
                                        let existing = item
                                            .windows
                                            .iter()
                                            .find(|w| {
                                                dock_win32::window_matches_process(
                                                    w.hwnd,
                                                    w.process_id,
                                                )
                                            })
                                            .map(|w| w.hwnd);
                                        if existing.is_none()
                                            && (item.is_running()
                                                || item.executable.starts_with("pid:"))
                                        {
                                            continue;
                                        }
                                        let _ = launch_or_activate(&item.executable, existing);
                                    }
                                }
                                ContextMenuAction::TogglePin => {
                                    if let Some(item) = hit_item {
                                        if item.pinned {
                                            state.apply(DockEvent::UnpinApp { id: item.id });
                                        } else if !item.executable.starts_with("pid:") {
                                            let pin_name = if item.name.chars().count() > 24 {
                                                std::path::Path::new(&item.executable)
                                                    .file_stem()
                                                    .and_then(|s| s.to_str())
                                                    .filter(|s| !s.is_empty())
                                                    .map(str::to_string)
                                                    .unwrap_or(item.name)
                                            } else {
                                                item.name
                                            };
                                            state.apply(DockEvent::PinApp(PinnedAppConfig {
                                                id: item.id,
                                                name: pin_name,
                                                executable: item.executable,
                                                args: Vec::new(),
                                                custom_icon: None,
                                            }));
                                        }
                                        let _ = state.config.save_to_path(config_path);
                                        needs_redraw = true;
                                    }
                                }
                                ContextMenuAction::CloseAllWindows => {
                                    if let Some(item) = hit_item {
                                        for w in &item.windows {
                                            if dock_win32::window_matches_process(
                                                w.hwnd,
                                                w.process_id,
                                            ) {
                                                close_window(w.hwnd);
                                            }
                                        }
                                    }
                                }
                                ContextMenuAction::ToggleOnlyMinimized => {
                                    state.config.dock.only_show_minimized =
                                        !state.config.dock.only_show_minimized;
                                    let open_windows = enumerate_user_windows();
                                    let _ = state.apply(DockEvent::WindowsSynced(open_windows));
                                    warm_icons(state, icons);
                                    let _ = state.config.save_to_path(config_path);
                                    needs_redraw = true;
                                }
                                ContextMenuAction::ToggleHideOnMaximized => {
                                    state.config.dock.hide_on_maximized =
                                        !state.config.dock.hide_on_maximized;
                                    state.recompute_visibility();
                                    physics.set_hidden_progress(state.is_hidden());
                                    let _ = state.config.save_to_path(config_path);
                                    needs_redraw = true;
                                }
                                ContextMenuAction::CycleTheme => {
                                    state.config.appearance.theme =
                                        state.config.appearance.theme.next();
                                    let _ = state.config.save_to_path(config_path);
                                    needs_redraw = true;
                                }
                                ContextMenuAction::ToggleSeparateBlocks => {
                                    state.config.appearance.separate_blocks =
                                        !state.config.appearance.separate_blocks;
                                    let _ = state.config.save_to_path(config_path);
                                    needs_redraw = true;
                                }
                                ContextMenuAction::ToggleAutoHide => {
                                    state.config.dock.auto_hide = !state.config.dock.auto_hide;
                                    state.recompute_visibility();
                                    physics.set_hidden_progress(state.is_hidden());
                                    let _ = state.config.save_to_path(config_path);
                                    needs_redraw = true;
                                }
                                ContextMenuAction::ToggleNativeTaskbar => {
                                    let want_hide = taskbar_guard.is_none();
                                    if want_hide {
                                        (*watchdog, *taskbar_guard) = hide_with_watchdog();
                                        state.config.dock.hide_native_taskbar =
                                            taskbar_guard.is_some();
                                    } else {
                                        state.config.dock.hide_native_taskbar = false;
                                        *taskbar_guard = None;
                                        stop_watchdog(watchdog);
                                    }
                                    needs_redraw = true;
                                    let _ = state.config.save_to_path(config_path);
                                }
                                ContextMenuAction::ToggleStartWithWindows => {
                                    state.config.dock.start_with_windows =
                                        !state.config.dock.start_with_windows;
                                    set_start_with_windows(state.config.dock.start_with_windows);
                                    let _ = state.config.save_to_path(config_path);
                                }
                                ContextMenuAction::OpenConfigFile => {
                                    if !config_path.exists() {
                                        let _ = state.config.save_to_path(config_path);
                                    }
                                    let _ =
                                        launch_or_activate(&config_path.to_string_lossy(), None);
                                }
                                ContextMenuAction::QuitDock => return,
                            }
                        }
                    }
                    WindowUiEvent::Closed => return,
                }
            }

            // 2. Drain `Alt+Space` Quick Search launcher events.
            if let Some(l) = launcher.as_mut() {
                let mut all_events: Vec<LauncherEvent> =
                    pending_launcher_events.drain(..).collect();
                all_events.extend(l.poll_events());
                for lev in all_events {
                    if !l.is_visible() {
                        break;
                    }
                    match lev {
                        LauncherEvent::QueryChanged(query) => {
                            current_search_query = query;
                            current_search_results = search_spotlight(
                                &current_search_query,
                                current_search_category,
                                state,
                                &spotlight_index,
                                7,
                            );
                            l.set_results(&current_search_results);
                        }
                        LauncherEvent::CategoryChanged(cat) => {
                            current_search_category = cat;
                            current_search_results = search_spotlight(
                                &current_search_query,
                                current_search_category,
                                state,
                                &spotlight_index,
                                7,
                            );
                            l.set_results(&current_search_results);
                        }
                        LauncherEvent::ExecuteSelected(idx) => {
                            if let Some(selected) = current_search_results.get(idx).cloned() {
                                l.hide();
                                match selected.kind {
                                    SearchResultKind::RunningWindow { hwnd } => {
                                        if state.items.iter().flat_map(|i| &i.windows).any(|w| {
                                            w.hwnd == hwnd
                                                && dock_win32::window_matches_process(
                                                    hwnd,
                                                    w.process_id,
                                                )
                                        }) {
                                            let _ = launch_or_activate("", Some(hwnd));
                                        }
                                    }
                                    SearchResultKind::PinnedApp { executable } => {
                                        let _ = launch_or_activate(&executable, None);
                                    }
                                    SearchResultKind::InstalledApp { path }
                                    | SearchResultKind::LocalFile { path } => {
                                        let _ = launch_or_activate(&path, None);
                                    }
                                    SearchResultKind::CalculatorResult { value } => {
                                        if !copy_text_to_clipboard(window.raw_hwnd, &value) {
                                            warn!("calculator clipboard unavailable");
                                        }
                                    }
                                    SearchResultKind::SystemCommand { command_id } => {
                                        match command_id {
                                            "lock" => lock_workstation(),
                                            "settings" => {
                                                let _ = launch_or_activate("ms-settings:", None);
                                            }
                                            "taskmgr" => {
                                                let _ = launch_or_activate("taskmgr.exe", None);
                                            }
                                            "control" => {
                                                let _ = launch_or_activate("control.exe", None);
                                            }
                                            "explorer" => {
                                                let _ = launch_or_activate("explorer.exe", None);
                                            }
                                            "toggle_blocks" => {
                                                state.config.appearance.separate_blocks =
                                                    !state.config.appearance.separate_blocks;
                                                let _ = state.config.save_to_path(config_path);
                                                needs_redraw = true;
                                            }
                                            "toggle_autohide" => {
                                                state.config.dock.auto_hide =
                                                    !state.config.dock.auto_hide;
                                                state.recompute_visibility();
                                                physics.set_hidden_progress(state.is_hidden());
                                                let _ = state.config.save_to_path(config_path);
                                                needs_redraw = true;
                                            }
                                            "cycle_theme" => {
                                                state.config.appearance.theme =
                                                    state.config.appearance.theme.next();
                                                let _ = state.config.save_to_path(config_path);
                                                needs_redraw = true;
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                        LauncherEvent::Dismissed => l.hide(),
                    }
                }
            }

            if let Ok(idx) = index_rx.try_recv() {
                spotlight_index = idx;
                if let Some(l) = launcher.as_ref().filter(|l| l.is_visible()) {
                    current_search_results = search_spotlight(
                        &current_search_query,
                        current_search_category,
                        state,
                        &spotlight_index,
                        7,
                    );
                    l.set_results(&current_search_results);
                }
            }
            // 3. React immediately to `SetWinEventHook` desktop window changes.
            if watcher.take_dirty() {
                if let Some(guard) = taskbar_guard.as_ref() {
                    let _ = guard.ensure_hidden();
                }
                if let Some(host) = tray_host.as_ref() {
                    host.ensure_topmost();
                }
                // Defer the expensive EnumWindows/icon pass so a dock click is not blocked
                // on the same frame as activation or minimize.
                let soon = Instant::now() + Duration::from_millis(32);
                pending_window_resync = Some(pending_window_resync.unwrap_or(soon).min(soon));
                pending_window_resync_late =
                    Some(Instant::now() + Duration::from_millis(260));
                let maximized =
                    is_foreground_maximized(window.raw_hwnd, window.current_monitor_rect());
                if state.apply(DockEvent::MaximizedChanged(maximized)) {
                    physics.set_hidden_progress(state.is_hidden());
                    if state.is_hidden() {
                        if let Some(p) = preview.as_mut() {
                            p.hide();
                        }
                    }
                    needs_redraw = true;
                }
            }

            let now = Instant::now();
            if pending_wake.as_ref().is_some_and(|w| now >= w.0) {
                if let Some((_, original_fg, entry, exe, pids, sx, sy)) = pending_wake.take() {
                    let fg =
                        unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
                    if fg == original_fg
                        && !pids
                            .iter()
                            .any(|&pid| dock_win32::window_matches_process(fg.0 as u64, pid))
                        && tray_host
                            .as_ref()
                            .and_then(|h| h.find_for_app(&pids, &exe))
                            .is_some_and(|live| {
                                (
                                    live.hwnd,
                                    live.owner_pid,
                                    live.uid,
                                    live.guid,
                                    live.callback_msg,
                                    live.version,
                                ) == (
                                    entry.hwnd,
                                    entry.owner_pid,
                                    entry.uid,
                                    entry.guid,
                                    entry.callback_msg,
                                    entry.version,
                                )
                            })
                    {
                        if !dock_win32::systray::dispatch_tray_click(
                            &entry,
                            dock_win32::systray::TrayClickKind::LeftClick,
                            sx,
                            sy,
                        ) {
                            warn!(%exe,"tray wake failed");
                        }
                        pending_window_resync = Some(now + Duration::from_millis(120));
                    }
                }
            }
            let dt = (now - last_tick).as_secs_f32();
            last_tick = now;

            if pending_window_resync.is_some_and(|due| now >= due)
                || pending_window_resync_late.is_some_and(|due| now >= due)
            {
                if pending_window_resync.is_some_and(|due| now >= due) {
                    pending_window_resync = None;
                }
                if pending_window_resync_late.is_some_and(|due| now >= due) {
                    pending_window_resync_late = None;
                }
                let open_windows = enumerate_user_windows();
                if state.apply(DockEvent::WindowsSynced(open_windows)) {
                    warm_icons(state, icons);
                    needs_redraw = true;
                }
            }

            // 4. Auto-hide bottom edge reveal, wake-collapse cursor guard, maximized check, & FollowCursor.
            if now.duration_since(last_edge_poll) >= Duration::from_millis(120) {
                last_edge_poll = now;
                needs_redraw |= retry_frame;
                if let (Some(host), Some(drawer)) = (tray_host.as_ref(), tray_drawer.as_mut()) {
                    if drawer.is_visible() {
                        drawer.refresh(host.snapshot_icons());
                    }
                }

                // Deterministically collapse a wake-revealed dock when the cursor leaves the dock
                // area (even if Windows drops WM_MOUSELEAVE on WS_EX_NOACTIVATE popups).
                if (state.wake_revealed || state.pointer_pos.is_some()) && state.drag.is_none() {
                    if let Some((sx, sy)) = cursor_pos() {
                        let inside = in_dock_zone(
                            &last_frame,
                            (sx, sy),
                            (window.origin_x, window.origin_y),
                            window.height as f32,
                            state.config.dock.bottom_margin,
                        );
                        if !inside && state.apply(DockEvent::PointerLeft) {
                            physics.set_hidden_progress(state.is_hidden());
                            if let Some(p) = preview.as_mut() {
                                p.hide();
                            }
                            needs_redraw = true;
                        }
                    }
                }

                if state.config.dock.multi_monitor_mode == MultiMonitorMode::FollowCursor
                    && state.pointer_pos.is_none()
                    && state.drag.is_none()
                    && !tray_drawer.as_ref().is_some_and(|d| d.is_visible())
                    && !clock_popup.as_ref().is_some_and(|c| c.is_visible())
                    && !ime_popup.as_ref().is_some_and(|i| i.is_visible())
                {
                    if let Some(mon) = monitor_at_cursor() {
                        let previous_size = (window.width, window.height);
                        if window.move_to_monitor(mon) {
                            state.wake_pill_hovered = false;
                            if previous_size != (window.width, window.height) {
                                if let Err(err) =
                                    renderer.resize(window.width as u32, window.height as u32)
                                {
                                    warn!(%err, "failed to resize swapchain after monitor change");
                                }
                            }
                            needs_redraw = true;
                        }
                    }
                }

                let maximized =
                    is_foreground_maximized(window.raw_hwnd, window.current_monitor_rect());
                if state.apply(DockEvent::MaximizedChanged(maximized)) {
                    physics.set_hidden_progress(state.is_hidden());
                    if state.is_hidden() {
                        if let Some(p) = preview.as_mut() {
                            p.hide();
                        }
                    }
                    needs_redraw = true;
                }

                if state.config.dock.auto_hide {
                    let at_edge = is_cursor_at_bottom_edge(window.current_monitor_rect(), 4)
                        || (state.edge_revealed
                            && cursor_pos().is_some_and(|pos| {
                                in_dock_zone(
                                    &last_frame,
                                    pos,
                                    (window.origin_x, window.origin_y),
                                    window.height as f32,
                                    state.config.dock.bottom_margin,
                                )
                            }));
                    if state.apply(DockEvent::EdgeRevealTriggered(at_edge)) {
                        physics.set_hidden_progress(state.is_hidden());
                        needs_redraw = true;
                    }
                }
            }

            // 5. 1-second tick for taskbar anti-resurrection, fullscreen, CPU/RAM, SMTC, and clock.
            if now.duration_since(last_slow_poll) >= Duration::from_secs(1) {
                last_slow_poll = now;

                if watchdog
                    .as_mut()
                    .is_some_and(|child| !matches!(child.try_wait(), Ok(None)))
                {
                    warn!("watchdog unavailable, restoring taskbar");
                    *watchdog = None;
                    *taskbar_guard = None;
                    needs_redraw = true;
                }
                sync_appbar(taskbar_guard.is_some(), window, state, &last_frame, appbar);

                if let Some(guard) = taskbar_guard.as_ref() {
                    let _ = guard.ensure_hidden();
                }
                if let Some(host) = tray_host.as_ref() {
                    host.ensure_topmost();
                }

                // Periodic self-healing window sync so minimized/restored apps never go stale.
                let open_windows = enumerate_user_windows();
                if state.apply(DockEvent::WindowsSynced(open_windows)) {
                    warm_icons(state, icons);
                    needs_redraw = true;
                }

                if let Some(popup) = clock_popup.as_mut().filter(|p| p.is_visible()) {
                    popup.refresh(unread_summaries(state));
                }

                let fullscreen = is_fullscreen_app_active();
                if state.apply(DockEvent::FullscreenChanged(fullscreen)) {
                    physics.set_hidden_progress(state.is_hidden());
                    if state.is_hidden() {
                        if let Some(p) = preview.as_mut() {
                            p.hide();
                        }
                    }
                    needs_redraw = true;
                }

                let ctx = WidgetContext {
                    now_unix_secs: unix_now(),
                    utc_offset_secs: 0,
                    local_clock: local_clock_now(),
                    ime_label: None,
                    metrics: sys_sampler.sample(),
                    now_playing: media_monitor.snapshot(),
                };
                for w in left_widgets.iter_mut().chain(right_widgets.iter_mut()) {
                    if w.update(&ctx) {
                        needs_redraw = true;
                    }
                }
            }

            // Revalidate after sync, visibility transitions and synthetic pointer leave.
            let valid_preview = !state.is_hidden()
                && state.drag.is_none()
                && !launcher.as_ref().is_some_and(|l| l.is_visible())
                && !tray_drawer.as_ref().is_some_and(|d| d.is_visible())
                && !clock_popup.as_ref().is_some_and(|c| c.is_visible())
                && !ime_popup.as_ref().is_some_and(|i| i.is_visible())
                && state.hover_preview.as_ref().is_some_and(|hp| {
                    state.hovered_item == Some(hp.item_index)
                        && hp.windows.first().is_some_and(|w| {
                            state
                                .items
                                .get(hp.item_index)
                                .and_then(|i| i.windows.first())
                                .is_some_and(|live| {
                                    (live.hwnd, live.process_id) == (w.hwnd, w.process_id)
                                })
                        })
                });
            if !valid_preview {
                preview_due = None;
                if preview_visible {
                    if let Some(p) = preview.as_mut() {
                        p.hide();
                    }
                    preview_visible = false;
                    needs_redraw = true;
                }
            } else if preview_due.is_some_and(|due| now >= due) {
                preview_due = None;
                if preview.is_some()
                    && state
                        .hover_preview
                        .as_ref()
                        .and_then(|hp| hp.windows.first())
                        .is_some_and(|w| dock_win32::window_matches_process(w.hwnd, w.process_id))
                {
                    sync_dwm_preview(window, state, preview);
                    preview_visible = true;
                    needs_redraw = true;
                }
            }

            if needs_redraw {
                let left_models = collect_widget_models(left_widgets);
                let right_models = collect_widget_models(right_widgets);
                let expand_for_mag = !state.is_wake_pill_mode()
                    && !state.is_hidden()
                    && state.config.magnification.enabled
                    && !state.items.is_empty()
                    && (state.hovered_item.is_some()
                        || state.drag.is_some()
                        || physics.has_active_icon_motion());
                let (want_w, want_h, want_bottom) =
                    desired_dock_surface_size(state, &left_models, &right_models, expand_for_mag);
                let was_wake =
                    window.height == WAKE_SURFACE_HEIGHT && window.width == WAKE_SURFACE_WIDTH;
                let (old_ox, old_oy) = (window.origin_x, window.origin_y);
                if window.sync_compact_bounds(want_w, want_h, want_bottom) {
                    if let Some((px, py)) = &mut state.pointer_pos {
                        *px += old_ox.saturating_sub(window.origin_x) as f32;
                        *py += old_oy.saturating_sub(window.origin_y) as f32;
                    }
                    if let Some(drag) = &mut state.drag {
                        let dx = old_ox.saturating_sub(window.origin_x) as f32;
                        drag.start_x += dx;
                        drag.current_x += dx;
                    }
                    if state.is_wake_pill_mode() != was_wake || state.manually_hidden {
                        state.hovered_item = None;
                        state.hovered_widget = None;
                        state.hover_preview = None;
                        preview_due = None;
                        preview_visible = false;
                        if let Some(p) = preview.as_mut() {
                            p.hide();
                        }
                        if let Some(t) = tooltip_popup.as_mut() {
                            t.hide();
                        }
                    }
                    if state.manually_hidden {
                        if let Some(i) = ime_popup.as_mut() {
                            i.hide();
                        }
                        if let Some(d) = tray_drawer.as_mut() {
                            d.hide();
                        }
                        if let Some(c) = clock_popup.as_mut() {
                            c.hide();
                        }
                    }
                    if let Err(err) = renderer.resize(window.width as u32, window.height as u32) {
                        warn!(%err, "failed to resize swapchain for compact dock bounds");
                    }
                }
                let mag_pointer_x = if state.is_hidden()
                    || state.hovered_widget.is_some()
                    || (state.hovered_item.is_none() && state.drag.is_none())
                {
                    None
                } else {
                    state.pointer_pos.map(|(x, _)| x)
                };
                let mut surface_dock_cfg = state.config.dock.clone();
                surface_dock_cfg.bottom_margin = 2.;
                last_frame = physics.step_three_zone(
                    &left_models,
                    state.items.len(),
                    &right_models,
                    mag_pointer_x,
                    window.width as f32,
                    window.height as f32,
                    dt,
                    &surface_dock_cfg,
                    &state.config.magnification,
                );
                if let Some(hp) = state.hover_preview.as_mut() {
                    if let Some(slot) = last_frame.items.get(hp.item_index) {
                        hp.anchor_x = slot.center_x;
                        hp.anchor_y = slot.bottom_y - slot.size;
                    }
                }
                update_hit_bounds(
                    window,
                    state,
                    &last_frame,
                    state.config.dock.icon_size * state.config.magnification.max_scale,
                );
                sync_backdrop(window, state, &last_frame, backdrop);
                sync_appbar(taskbar_guard.is_some(), window, state, &last_frame, appbar);
                let hovered_widget_idx = state.hovered_widget.as_deref().and_then(|wid| {
                    last_frame
                        .widgets
                        .iter()
                        .position(|w| w.model.widget_id == wid)
                });
                let allow_tooltip = !preview_visible
                    && state.drag.is_none()
                    && !launcher.as_ref().is_some_and(|l| l.is_visible())
                    && !clock_popup.as_ref().is_some_and(|c| c.is_visible())
                    && !tray_drawer.as_ref().is_some_and(|d| d.is_visible())
                    && !ime_popup.as_ref().is_some_and(|i| i.is_visible());
                sync_floating_tooltip(
                    window,
                    state,
                    &last_frame,
                    hovered_widget_idx,
                    allow_tooltip,
                    tooltip_popup,
                );
                let extras = FrameExtras {
                    hovered_item: state.hovered_item,
                    hovered_widget: hovered_widget_idx,
                    dragged_item: state.drag.filter(|d| d.is_dragging).map(|d| d.item_index),
                    show_tooltip: false,
                    show_wake_pill: state.is_wake_pill_mode(),
                    wake_pill_hovered: state.wake_pill_hovered,
                };
                retry_frame = false;
                if let Err(err) = renderer.render_frame(
                    &last_frame,
                    &state.items,
                    icons,
                    &effective_appearance(&state.config.appearance, backdrop.is_some()),
                    state.config.dock.corner_radius,
                    extras,
                ) {
                    retry_frame = true;
                    warn!(%err, "render frame failed");
                    failed_frames += 1;
                    // Retrying Present on a removed device never recovers.
                    if failed_frames == 3 {
                        dock_win32::log_render_failure(&err);
                        // A HWND can have only one topmost DirectComposition target.
                        drop(renderer);
                        match create_renderer(
                            window.raw_hwnd,
                            window.width as u32,
                            window.height as u32,
                        ) {
                            Ok(new) => renderer = new,
                            Err(err) => {
                                dock_win32::log_render_failure(&err);
                                return;
                            }
                        }
                    }
                    if failed_frames >= 10 {
                        dock_win32::log_render_failure(&err);
                        warn!("persistent render failure, restoring native taskbar");
                        return;
                    }
                } else {
                    failed_frames = 0;
                }
                let tighten = expand_for_mag
                    && state.hovered_item.is_none()
                    && state.drag.is_none()
                    && !physics.has_active_icon_motion();
                needs_redraw = (last_frame.is_animating || tighten) && !retry_frame;
            } else if !launcher_input {
                std::thread::sleep(Duration::from_millis(16));
            }
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (
            window,
            watcher,
            tray_host,
            tray_drawer,
            clock_popup,
            ime_popup,
            tooltip_popup,
            preview,
            launcher,
            appbar,
            backdrop,
            media_monitor,
            watchdog,
            taskbar_guard,
            sys_sampler,
            state,
            icons,
            physics,
            left_widgets,
            right_widgets,
            renderer,
            last_frame,
            config_path,
        );
        info!("non-Windows host detected; run `cargo test --workspace` to test core logic, or build on Windows 11 (`x86_64-pc-windows-msvc`).");
    }
}

#[cfg(any(windows, test))]
fn unread_summaries(state: &DockState) -> Vec<dock_win32::clock_popup::NotificationSummary> {
    state
        .items
        .iter()
        .filter_map(|item| {
            let count = item.unread_badge.filter(|&n| n > 0)?;
            let win = item.windows.iter().find(|w| {
                w.hwnd != 0
                    && w.process_id != 0
                    && dock_core::state::parse_unread_badge(&w.title).is_some()
            })?;
            Some(dock_win32::clock_popup::NotificationSummary {
                app_name: item.name.clone(),
                count,
                hwnd: win.hwnd,
                process_id: win.process_id,
            })
        })
        .take(2)
        .collect()
}

#[test]
fn unread_summary_targets_the_window_with_the_badge() {
    let mut state = DockState::new(DockConfig::default());
    let win = |hwnd, title: &str| dock_core::WindowInfo {
        hwnd,
        process_id: 12,
        title: title.into(),
        executable_path: "chat.exe".into(),
        is_foreground: false,
        is_minimized: false,
    };
    state.apply(DockEvent::WindowsSynced(vec![
        win(1, "Chat"),
        win(2, "(4) Chat"),
    ]));
    let rows = unread_summaries(&state);
    assert_eq!(
        (rows[0].hwnd, rows[0].process_id, rows[0].count),
        (2, 12, 4)
    );
    state.apply(DockEvent::WindowsSynced(vec![win(1, "Chat")]));
    assert!(unread_summaries(&state).is_empty());
}

#[cfg(windows)]
fn sync_floating_tooltip(
    window: &DockWindowHandle,
    state: &DockState,
    layout: &DockLayoutFrame,
    hovered_widget_idx: Option<usize>,
    allow_tooltip: bool,
    tooltip_popup: &mut Option<DockTooltipPopup>,
) {
    let Some(tip) = tooltip_popup.as_mut() else {
        return;
    };
    if !allow_tooltip {
        tip.hide();
        return;
    }
    let dark = state.config.appearance.theme.is_dark();
    if state.is_wake_pill_mode() {
        if state.wake_pill_hovered {
            let wp = layout.wake_pill;
            let (sx, sy) = window.client_to_screen(wp.left + wp.width * 0.5, wp.top);
            tip.show("点击唤出 Dock", sx, sy, window.current_monitor_rect(), dark);
        } else {
            tip.hide();
        }
        return;
    }
    if state.is_hidden() {
        tip.hide();
        return;
    }
    let target = if let Some(idx) = state.hovered_item {
        layout
            .items
            .get(idx)
            .zip(state.items.get(idx))
            .map(|(slot, item)| (slot.center_x, slot.bottom_y - slot.size, item.name.clone()))
    } else if let Some(i) = hovered_widget_idx {
        layout.widgets.get(i).map(|w| {
            let label = match w.model.widget_id.as_str() {
                "start" => "开始",
                "search" => "聚焦搜索 (Alt+Space)",
                "sysmon" => "任务管理器",
                "media" => "播放 / 暂停",
                "volume" => "滚轮调音量 · 点击静音",
                "tray" => "隐藏的图标",
                "pixpin" => "PixPin 截图",
                "ime" => "输入法切换",
                "clock" => "日历与通知",
                other => other,
            };
            (w.left + w.width * 0.5, w.top, label.to_string())
        })
    } else {
        None
    };
    if let Some((cx, top, label)) = target {
        let (sx, sy) = window.client_to_screen(cx, top);
        tip.show(&label, sx, sy, window.current_monitor_rect(), dark);
    } else {
        tip.hide();
    }
}
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn execute_widget_action(
    action: dock_core::WidgetAction,
    dock_hwnd: usize,
    anchor_screen: (i32, i32),
    monitor: dock_win32::MonitorRect,
    state: &DockState,
    tray_host: &Option<SystemTrayHost>,
    tray_drawer: &mut Option<TrayDrawerPopup>,
    clock_popup: &mut Option<ClockCalendarPopup>,
    ime_popup: &mut Option<ImeSwitcherPopup>,
    launcher: &mut Option<QuickSearchPopup>,
) {
    use dock_core::WidgetAction;
    use dock_win32::launch_or_activate;
    use dock_win32::sysinfo::{
        open_input_method_switcher, open_notification_center, open_start_menu, open_windows_search,
        send_media_key, trigger_pixpin_screenshot, MediaKey,
    };

    use dock_win32::systray::process_exe_path;

    let dark = state.config.appearance.theme.is_dark();

    match action {
        WidgetAction::OpenStartMenu => {
            if let Some(c) = clock_popup.as_mut() {
                c.hide();
            }
            if let Some(d) = tray_drawer.as_mut() {
                d.hide();
            }
            if let Some(i) = ime_popup.as_mut() {
                i.hide();
            }
            if let Some(l) = launcher.as_mut() {
                l.hide();
            }
            open_start_menu();
        }
        WidgetAction::OpenWindowsSearch => open_windows_search(),
        WidgetAction::ToggleTrayOverflow => {
            if let Some(i) = ime_popup.as_mut() {
                i.hide();
            }
            if let Some(l) = launcher.as_mut() {
                l.hide();
            }
            if let Some(c) = clock_popup.as_mut() {
                c.hide();
            }
            if let (Some(host), Some(drawer)) = (tray_host.as_ref(), tray_drawer.as_mut()) {
                let entries = host.snapshot_icons();
                if entries.is_empty() && !drawer.is_visible() {
                    host.refresh();
                }
                drawer.toggle(entries, anchor_screen.0, anchor_screen.1, monitor, dark);
            } else {
                warn!("built-in tray unavailable");
            }
        }
        WidgetAction::TriggerPixPinScreenshot => {
            if let Some(i) = ime_popup.as_mut() {
                i.hide();
            }
            if let Some(l) = launcher.as_mut() {
                l.hide();
            }
            if let Some(d) = tray_drawer.as_mut() {
                d.hide();
            }
            if let Some(c) = clock_popup.as_mut() {
                c.hide();
            }
            let exact_exe = tray_host
                .as_ref()
                .and_then(|host| host.find_by_name("pixpin"))
                .filter(|entry| dock_win32::window_matches_process(entry.hwnd, entry.owner_pid))
                .and_then(|entry| process_exe_path(entry.owner_pid));
            trigger_pixpin_screenshot(exact_exe);
        }
        WidgetAction::OpenInputMethodSwitcher => {
            if let Some(c) = clock_popup.as_mut() {
                c.hide();
            }
            if let Some(d) = tray_drawer.as_mut() {
                d.hide();
            }
            if let Some(l) = launcher.as_mut() {
                l.hide();
            }
            if let Some(popup) = ime_popup.as_mut() {
                popup.toggle(dock_hwnd, anchor_screen.0, anchor_screen.1, monitor, dark);
            } else {
                open_input_method_switcher();
            }
        }
        WidgetAction::OpenNotificationCenter => {
            if let Some(i) = ime_popup.as_mut() {
                i.hide();
            }
            if let Some(l) = launcher.as_mut() {
                l.hide();
            }
            if let Some(d) = tray_drawer.as_mut() {
                d.hide();
            }
            if let Some(popup) = clock_popup.as_mut() {
                let notifications = unread_summaries(state);
                popup.toggle(
                    notifications,
                    anchor_screen.0,
                    anchor_screen.1,
                    monitor,
                    dark,
                );
            } else {
                open_notification_center();
            }
        }
        WidgetAction::MediaPlayPause => send_media_key(MediaKey::PlayPause),
        WidgetAction::VolumeMuteToggle => send_media_key(MediaKey::VolumeMute),
        WidgetAction::VolumeStep { delta } => {
            if delta > 0 {
                send_media_key(MediaKey::VolumeUp);
            } else if delta < 0 {
                send_media_key(MediaKey::VolumeDown);
            }
        }
        WidgetAction::RunCommand { program, .. } => {
            let _ = launch_or_activate(&program, None);
        }
        WidgetAction::None | WidgetAction::TogglePopup { .. } | WidgetAction::RequestRefresh => {}
    }
}

#[cfg(windows)]
fn sync_dwm_preview(
    window: &DockWindowHandle,
    state: &DockState,
    preview: &mut Option<DwmThumbnailPreview>,
) {
    let Some(preview) = preview.as_mut() else {
        return;
    };
    if let Some(hp) = &state.hover_preview {
        if let Some(win) = hp.windows.first() {
            let (sx, sy) = window.client_to_screen(hp.anchor_x, hp.anchor_y);
            preview.show(win.hwnd, sx, sy);
            return;
        }
    }
    preview.hide();
}

fn install_panic_logger(path: PathBuf) {
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let thread = std::thread::current();
            let tname = thread.name().unwrap_or("<unnamed>");
            let _ = writeln!(
                f,
                "[PANIC] version={} thread={} {}",
                env!("CARGO_PKG_VERSION"),
                tname,
                info
            );
        }
    }));
}

fn resolve_config_path() -> PathBuf {
    if let Some(portable) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("config.toml")))
    {
        if portable.exists() {
            return portable;
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata)
                .join("Windows11Dock")
                .join("config.toml");
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("config.toml")))
        .unwrap_or_else(|| PathBuf::from("config.toml"))
}

fn hide_with_watchdog() -> (Option<Child>, Option<TaskbarGuard>) {
    let pinned = !taskbar::is_native_taskbar_autohide();
    let areas = taskbar::snapshot_work_areas();
    let min_animate = taskbar::minimize_animation();
    if let Some(child) = spawn_watchdog(pinned, &areas, min_animate) {
        (
            Some(child),
            Some(TaskbarGuard::hide_with_snapshot(pinned, areas)),
        )
    } else {
        warn!("dock-watchdog unavailable; keeping native Windows taskbar visible");
        (None, None)
    }
}

// Disarm this session only after Drop has finished restoring Explorer.
fn stop_watchdog(watchdog: &mut Option<Child>) {
    if let Some(mut child) = watchdog.take() {
        if child.kill().is_ok() {
            let _ = child.wait();
        }
    }
}

fn spawn_watchdog(
    restore_pinned: bool,
    areas: &[taskbar::WorkArea],
    restore_min_animate: Option<i32>,
) -> Option<Child> {
    let exe = std::env::current_exe().ok()?;
    let watchdog_name = if cfg!(windows) {
        "dock-watchdog.exe"
    } else {
        "dock-watchdog"
    };
    let watchdog_path = exe.parent()?.join(watchdog_name);
    if !watchdog_path.exists() {
        warn!(path = %watchdog_path.display(), "dock-watchdog binary not found next to dock-app");
        return None;
    }

    let pid = std::process::id().to_string();
    let mut cmd = Command::new(&watchdog_path);
    cmd.args(["--pid", &pid]);
    for area in areas {
        cmd.arg("--work-area").args(area.iter().map(i32::to_string));
    }
    if restore_pinned {
        cmd.arg("--restore-pinned");
    }
    if let Some(value) = restore_min_animate {
        cmd.arg("--restore-min-animate").arg(value.to_string());
    }
    match cmd.spawn() {
        Ok(child) => {
            info!(
                watchdog_pid = child.id(),
                restore_pinned, "spawned dock-watchdog"
            );
            Some(child)
        }
        Err(err) => {
            warn!(%err, "failed to spawn dock-watchdog");
            None
        }
    }
}
