use crate::config::{DockConfig, PinnedAppConfig};
use serde::{Deserialize, Serialize};

/// Snapshot of a top-level Windows application window reported by `dock-win32`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub hwnd: u64,
    pub process_id: u32,
    pub title: String,
    pub executable_path: String,
    pub is_foreground: bool,
    pub is_minimized: bool,
}

/// Unified dock icon item (either pinned, dynamically running, or both).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockItem {
    pub id: String,
    pub name: String,
    pub executable: String,
    pub pinned: bool,
    pub windows: Vec<WindowInfo>,
    pub unread_badge: Option<u32>,
}

impl DockItem {
    pub fn is_running(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn is_active(&self) -> bool {
        self.windows.iter().any(|w| w.is_foreground)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockVisibility {
    Visible,
    /// Collapsed into a sleek centered bottom wake bar while a maximized app is open.
    WakePill,
    AutoHidden,
    FullscreenHidden,
    ManuallyHidden,
}

/// Active pointer drag state for reordering pinned icons on the dock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragState {
    pub item_index: usize,
    pub start_x: f32,
    pub current_x: f32,
    pub is_dragging: bool,
}

/// Active DWM live thumbnail preview state for a hovered running application.
#[derive(Debug, Clone, PartialEq)]
pub struct HoverPreviewState {
    pub item_index: usize,
    pub anchor_x: f32,
    pub anchor_y: f32,
    pub windows: Vec<WindowInfo>,
}

/// Actions returned from the native right-click context menu on a dock icon or dock bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuAction {
    OpenOrFocus,
    TogglePin,
    CloseAllWindows,
    ToggleOnlyMinimized,
    ToggleHideOnMaximized,
    CycleTheme,
    ToggleSeparateBlocks,
    ToggleAutoHide,
    ToggleNativeTaskbar,
    ToggleStartWithWindows,
    OpenConfigFile,
    QuitDock,
}

/// Platform-agnostic events fed into `DockState::apply`.
#[derive(Debug, Clone)]
pub enum DockEvent {
    PointerMoved { x: f32, y: f32 },
    PointerLeft,
    PointerDown { item_index: usize, x: f32 },
    PointerUp,
    WindowsSynced(Vec<WindowInfo>),
    FullscreenChanged(bool),
    MaximizedChanged(bool),
    WakeBarClicked,
    EdgeRevealTriggered(bool),
    ToggleManualHide,
    HoveredItemChanged {
        item_index: Option<usize>,
        anchor_x: f32,
        anchor_y: f32,
    },
    HoveredWidgetChanged(Option<String>),
    ReorderPinned { from: usize, to: usize },
    PinApp(PinnedAppConfig),
    PinDroppedFile { path: String },
    UnpinApp { id: String },
}

/// Core pure-Rust Dock state machine.
#[derive(Debug, Clone)]
pub struct DockState {
    pub config: DockConfig,
    pub items: Vec<DockItem>,
    pub pointer_pos: Option<(f32, f32)>,
    pub hovered_item: Option<usize>,
    pub hovered_widget: Option<String>,
    pub hover_preview: Option<HoverPreviewState>,
    pub drag: Option<DragState>,
    pub visibility: DockVisibility,
    pub fullscreen_active: bool,
    pub maximized_active: bool,
    pub wake_revealed: bool,
    pub wake_pill_hovered: bool,
    pub edge_revealed: bool,
    pub manually_hidden: bool,
}

impl DockState {
    pub const DRAG_THRESHOLD_PX: f32 = 8.0;

    pub fn new(config: DockConfig) -> Self {
        let items = config
            .pinned_apps
            .iter()
            .map(|p| DockItem {
                id: p.id.clone(),
                name: p.name.clone(),
                executable: p.executable.clone(),
                pinned: true,
                windows: Vec::new(),
                unread_badge: None,
            })
            .collect();

        let visibility = if config.dock.auto_hide {
            DockVisibility::AutoHidden
        } else {
            DockVisibility::Visible
        };

        Self {
            config,
            items,
            pointer_pos: None,
            hovered_item: None,
            hovered_widget: None,
            hover_preview: None,
            drag: None,
            visibility,
            fullscreen_active: false,
            maximized_active: false,
            wake_revealed: false,
            wake_pill_hovered: false,
            edge_revealed: false,
            manually_hidden: false,
        }
    }

    pub fn is_wake_pill_mode(&self) -> bool {
        self.visibility == DockVisibility::WakePill
    }

    pub fn pinned_count(&self) -> usize {
        self.items.iter().filter(|i| i.pinned).count()
    }

    pub fn is_hidden(&self) -> bool {
        self.visibility != DockVisibility::Visible
    }

    /// Reduces an incoming event into state transitions. Returns `true` if redraw is needed.
    pub fn apply(&mut self, event: DockEvent) -> bool {
        match event {
            DockEvent::PointerMoved { x, y } => {
                self.pointer_pos = Some((x, y));
                if let Some(drag) = &mut self.drag {
                    drag.current_x = x;
                    if !drag.is_dragging && (x - drag.start_x).abs() >= Self::DRAG_THRESHOLD_PX {
                        drag.is_dragging = true;
                        self.hovered_item = None;
                        self.hover_preview = None;
                    }
                }
                true
            }
            DockEvent::PointerLeft => {
                let had_pointer = self.pointer_pos.take().is_some();
                let had_hover = self.hovered_item.take().is_some();
                let had_widget = self.hovered_widget.take().is_some();
                let had_preview = self.hover_preview.take().is_some();
                let had_drag = self.drag.take().is_some();
                let had_wake_hover = std::mem::take(&mut self.wake_pill_hovered);
                // Leaving a wake-revealed dock over a maximized window glides it back into the wake bar.
                let had_wake_reveal = if self.maximized_active && self.wake_revealed {
                    self.wake_revealed = false;
                    true
                } else {
                    false
                };
                let changed = had_pointer
                    || had_hover
                    || had_widget
                    || had_preview
                    || had_drag
                    || had_wake_hover
                    || had_wake_reveal;
                self.recompute_visibility();
                changed
            }
            DockEvent::PointerDown { item_index, x } => {
                if item_index < self.items.len() {
                    self.drag = Some(DragState {
                        item_index,
                        start_x: x,
                        current_x: x,
                        is_dragging: false,
                    });
                }
                false
            }
            DockEvent::PointerUp => self.drag.take().is_some(),
            DockEvent::HoveredItemChanged {
                item_index,
                anchor_x,
                anchor_y,
            } => {
                if self.drag.as_ref().map(|d| d.is_dragging).unwrap_or(false) {
                    return false;
                }
                let changed = self.hovered_item != item_index;
                self.hovered_item = item_index;
                self.hover_preview = item_index.and_then(|idx| {
                    let item = self.items.get(idx)?;
                    if item.windows.is_empty() {
                        None
                    } else {
                        Some(HoverPreviewState {
                            item_index: idx,
                            anchor_x,
                            anchor_y,
                            windows: item.windows.clone(),
                        })
                    }
                });
                changed
            }
            DockEvent::HoveredWidgetChanged(widget_id) => {
                if self.hovered_widget != widget_id {
                    self.hovered_widget = widget_id;
                    true
                } else {
                    false
                }
            }
            DockEvent::FullscreenChanged(is_fullscreen) => {
                if self.fullscreen_active != is_fullscreen {
                    self.fullscreen_active = is_fullscreen;
                    if is_fullscreen && !self.maximized_active {
                        self.hover_preview = None;
                        self.wake_revealed = false;
                    }
                    self.recompute_visibility();
                    true
                } else {
                    false
                }
            }
            DockEvent::MaximizedChanged(is_maximized) => {
                if self.maximized_active != is_maximized {
                    self.maximized_active = is_maximized;
                    if is_maximized {
                        self.hover_preview = None;
                        self.wake_revealed = false;
                    } else {
                        self.wake_revealed = false;
                        self.wake_pill_hovered = false;
                    }
                    self.recompute_visibility();
                    true
                } else {
                    false
                }
            }
            DockEvent::WakeBarClicked => {
                if self.visibility == DockVisibility::WakePill {
                    self.wake_revealed = true;
                    self.wake_pill_hovered = false;
                    self.recompute_visibility();
                    true
                } else {
                    false
                }
            }
            DockEvent::EdgeRevealTriggered(revealed) => {
                if self.edge_revealed != revealed {
                    self.edge_revealed = revealed;
                    self.recompute_visibility();
                    true
                } else {
                    false
                }
            }
            DockEvent::ToggleManualHide => {
                self.manually_hidden = !self.manually_hidden;
                if self.manually_hidden {
                    self.hover_preview = None;
                }
                self.recompute_visibility();
                true
            }
            DockEvent::WindowsSynced(windows) => self.sync_windows(windows),
            DockEvent::ReorderPinned { from, to } => self.reorder_pinned(from, to),
            DockEvent::PinDroppedFile { path } => {
                let stem = file_stem(&path);
                if stem.is_empty() {
                    return false;
                }
                self.apply(DockEvent::PinApp(PinnedAppConfig {
                    id: format!("pin:{}", stem.to_ascii_lowercase()),
                    name: stem,
                    executable: path,
                    args: Vec::new(),
                    custom_icon: None,
                }))
            }
            DockEvent::PinApp(app) => {
                if app.executable.is_empty() || app.executable.starts_with("pid:") {
                    return false;
                }
                if self.config.pinned_apps.iter().any(|p| p.id == app.id) {
                    return false;
                }
                if let Some(pos) = self.items.iter().position(|i| {
                    normalize_exe_name(&i.executable) == normalize_exe_name(&app.executable)
                }) {
                    if self.items[pos].pinned {
                        return false;
                    }
                    let mut existing = self.items.remove(pos);
                    existing.pinned = true;
                    existing.id = app.id.clone();
                    existing.name = app.name.clone();
                    let insert_pos = self.pinned_count();
                    self.items.insert(insert_pos, existing);
                    self.config.pinned_apps.push(app);
                    return true;
                }
                let insert_pos = self.pinned_count();
                self.config.pinned_apps.push(app.clone());
                self.items.insert(
                    insert_pos,
                    DockItem {
                        id: app.id,
                        name: app.name,
                        executable: app.executable,
                        pinned: true,
                        windows: Vec::new(),
                        unread_badge: None,
                    },
                );
                true
            }
            DockEvent::UnpinApp { id } => {
                let before_cfg = self.config.pinned_apps.len();
                self.config.pinned_apps.retain(|a| a.id != id);
                let mut changed = self.config.pinned_apps.len() != before_cfg;
                let mut still_running = Vec::new();
                while let Some(pos) = self.items.iter().position(|i| i.id == id && i.pinned) {
                    let mut item = self.items.remove(pos);
                    item.pinned = false;
                    if item.is_running() {
                        still_running.push(item);
                    }
                    changed = true;
                }
                self.items.extend(still_running);
                changed
            }
        }
    }

    pub fn recompute_visibility(&mut self) {
        if self.manually_hidden || !self.config.dock.hide_on_maximized {
            self.wake_revealed = false;
        }
        if self.manually_hidden {
            self.visibility = DockVisibility::ManuallyHidden;
        } else if self.config.dock.hide_on_maximized && self.maximized_active {
            self.visibility = if self.wake_revealed {
                DockVisibility::Visible
            } else {
                DockVisibility::WakePill
            };
        } else if self.config.dock.hide_on_fullscreen && self.fullscreen_active {
            self.visibility = DockVisibility::FullscreenHidden;
        } else if self.config.dock.auto_hide && !self.edge_revealed && self.pointer_pos.is_none() {
            self.visibility = DockVisibility::AutoHidden;
        } else {
            self.visibility = DockVisibility::Visible;
        }
        if self.is_hidden() {
            self.hovered_item = None;
            self.hovered_widget = None;
            self.hover_preview = None;
            self.drag = None;
            self.pointer_pos = None;
        }
    }

    fn sync_windows(&mut self, windows: Vec<WindowInfo>) -> bool {
        let previous = self.items.clone();

        for item in &mut self.items {
            item.windows.clear();
            item.unread_badge = None;
        }

        // Preserve the exact existing order of BOTH pinned and running apps so clicking
        // between apps never shuffles icons based on Z-order / MRU. New apps append at the end.
        for win in windows {
            let exe_key = normalize_exe_name(&win.executable_path);
            let win_badge = parse_unread_badge(&win.title);
            if let Some(existing) = self
                .items
                .iter_mut()
                .find(|item| normalize_exe_name(&item.executable) == exe_key)
            {
                if !existing.pinned && self.config.dock.only_show_minimized && !win.is_minimized {
                    continue;
                }
                if let Some(count) = win_badge {
                    existing.unread_badge =
                        Some(existing.unread_badge.unwrap_or(0).saturating_add(count));
                }
                existing.windows.push(win);
            } else {
                // When `only_show_minimized` is enabled, unpinned apps appear on the dock
                // only while minimized so active desktop windows keep the dock ultra-clean.
                if self.config.dock.only_show_minimized && !win.is_minimized {
                    continue;
                }
                let display_name = if win.title.is_empty() {
                    exe_key.clone()
                } else {
                    win.title.clone()
                };
                self.items.push(DockItem {
                    id: format!("dyn:{}", exe_key),
                    name: display_name,
                    executable: win.executable_path.clone(),
                    pinned: false,
                    windows: vec![win],
                    unread_badge: win_badge,
                });
            }
        }

        // Remove unpinned apps only after they have no remaining matching windows.
        self.items
            .retain(|item| item.pinned || !item.windows.is_empty());

        // A sync can remove a slot while a mouse button is down. Follow the
        // original application, never the new occupant of its old slot.
        if let Some(drag) = &mut self.drag {
            let target = previous.get(drag.item_index).and_then(|old| {
                self.items.iter().position(|it| it.id == old.id && it.executable == old.executable)
            });
            if let Some(index) = target {
                drag.item_index = index;
            } else {
                self.drag = None;
            }
        }
        if let Some(index) = self.hovered_item {
            let followed = previous.get(index).and_then(|old| {
                self.items
                    .iter()
                    .position(|item| item.id == old.id)
                    .map(|new_index| (old, new_index))
            });
            if let Some((old, new_index)) = followed {
                self.hovered_item = Some(new_index);
                let preview_hwnd = self
                    .hover_preview
                    .as_ref()
                    .and_then(|preview| preview.windows.first())
                    .map(|window| (window.hwnd, window.process_id));
                let preview_alive = preview_hwnd.is_some_and(|(hwnd, pid)| {
                    self.items[new_index]
                        .windows
                        .iter()
                        .any(|window| window.hwnd == hwnd && window.process_id == pid)
                });
                if preview_alive {
                    if let Some(preview) = &mut self.hover_preview {
                        preview.item_index = new_index;
                        preview.windows = self.items[new_index].windows.clone();
                    }
                } else if old.windows.first().map(|w| (w.hwnd, w.process_id))
                    != self.items[new_index]
                        .windows
                        .first()
                        .map(|w| (w.hwnd, w.process_id))
                {
                    // Keep the icon hover/magnification, but drop a stale DWM preview.
                    self.hover_preview = None;
                }
            } else {
                self.hovered_item = None;
                self.hover_preview = None;
            }
        }

        self.items != previous
    }

    fn reorder_pinned(&mut self, from: usize, to: usize) -> bool {
        let pinned_count = self.pinned_count();
        if from == to || from >= self.items.len() || to >= self.items.len() {
            return false;
        }
        // Pinned items reorder within [0..pinned_count); running apps reorder within [pinned_count..len).
        let both_pinned = from < pinned_count && to < pinned_count;
        let both_dynamic = from >= pinned_count && to >= pinned_count;
        if !both_pinned && !both_dynamic {
            return false;
        }
        if both_pinned && self.config.pinned_apps.len() != pinned_count {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        if both_pinned {
            let cfg_item = self.config.pinned_apps.remove(from);
            self.config.pinned_apps.insert(to, cfg_item);
        }
        if let Some(drag) = &mut self.drag {
            if drag.item_index == from {
                drag.item_index = to;
            }
        }
        true
    }
}

/// Extracts a leading or trailing unread notification badge count from a window title
/// (e.g. `"(3) Discord"`, `"Telegram (12)"`, `"微信 (5)"`, `"[2] QQ"`, `"(99+) Slack"`),
/// inspired by MyDockFinder's chat badges with zero DLL injection.
pub fn parse_unread_badge(title: &str) -> Option<u32> {
    let title = title.trim();
    for (open, close) in [('(', ')'), ('[', ']'), ('（', '）')] {
        let leading = title.strip_prefix(open).and_then(|s| s.split_once(close));
        let trailing = title.strip_suffix(close).and_then(|s| s.rsplit_once(open))
            .map(|(name, digits)| (digits, name));
        for (inner, name) in [leading, trailing].into_iter().flatten() {
            let inner = inner.trim();
            let digits = inner.strip_suffix('+').unwrap_or(inner);
            if name.trim().is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if let Ok(n) = digits.parse::<u32>() {
                if n > 0 {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn normalize_exe_name(path: &str) -> String {
    path.rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

fn file_stem(path: &str) -> String {
    let base = path.rsplit(|c| c == '\\' || c == '/').next().unwrap_or(path);
    match base.rfind('.') {
        Some(idx) if idx > 0 => base[..idx].to_string(),
        _ => base.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config_with_pins(only_show_minimized: bool) -> DockConfig {
        let mut cfg = DockConfig::default();
        cfg.dock.only_show_minimized = only_show_minimized;
        cfg.pinned_apps = vec![
            PinnedAppConfig {
                id: "explorer".into(),
                name: "File Explorer".into(),
                executable: r"C:\Windows\explorer.exe".into(),
                args: Vec::new(),
                custom_icon: None,
            },
            PinnedAppConfig {
                id: "terminal".into(),
                name: "Windows Terminal".into(),
                executable: "wt.exe".into(),
                args: Vec::new(),
                custom_icon: None,
            },
            PinnedAppConfig {
                id: "edge".into(),
                name: "Microsoft Edge".into(),
                executable: "msedge.exe".into(),
                args: Vec::new(),
                custom_icon: None,
            },
        ];
        cfg
    }

    #[test]
    fn merges_running_windows_into_pinned_and_appends_unpinned() {
        let mut state = DockState::new(test_config_with_pins(false));
        state.apply(DockEvent::WindowsSynced(vec![
            WindowInfo {
                hwnd: 101,
                process_id: 1000,
                title: "Documents".into(),
                executable_path: r"C:\Windows\explorer.exe".into(),
                is_foreground: true,
                is_minimized: false,
            },
            WindowInfo {
                hwnd: 202,
                process_id: 2000,
                title: "Visual Studio Code".into(),
                executable_path:
                    r"C:\Users\dev\AppData\Local\Programs\Microsoft VS Code\Code.exe".into(),
                is_foreground: false,
                is_minimized: false,
            },
        ]));

        assert_eq!(state.items.len(), 4);
        assert!(state.items[0].is_running());
        assert!(state.items[0].is_active());
        assert_eq!(state.items[3].id, "dyn:code.exe");
        assert!(!state.items[3].pinned);
    }

    #[test]
    fn fullscreen_and_manual_hide_override_visibility() {
        let mut state = DockState::new(DockConfig::default());
        assert_eq!(state.visibility, DockVisibility::Visible);
        state.apply(DockEvent::FullscreenChanged(true));
        assert_eq!(state.visibility, DockVisibility::FullscreenHidden);
        state.apply(DockEvent::FullscreenChanged(false));
        assert_eq!(state.visibility, DockVisibility::Visible);
        state.apply(DockEvent::ToggleManualHide);
        assert_eq!(state.visibility, DockVisibility::ManuallyHidden);
        state.apply(DockEvent::ToggleManualHide);
        assert_eq!(state.visibility, DockVisibility::Visible);
    }

    #[test]
    fn default_config_shows_all_running_unpinned_apps() {
        let mut state = DockState::new(DockConfig::default());
        assert!(!state.config.dock.only_show_minimized);
        state.apply(DockEvent::WindowsSynced(vec![
            WindowInfo {
                hwnd: 1,
                process_id: 10,
                title: "Active Browser".into(),
                executable_path: r"C:\Apps\chrome.exe".into(),
                is_foreground: true,
                is_minimized: false,
            },
            WindowInfo {
                hwnd: 2,
                process_id: 20,
                title: "Minimized Editor".into(),
                executable_path: r"C:\Apps\Code.exe".into(),
                is_foreground: false,
                is_minimized: true,
            },
        ]));
        assert_eq!(state.items.len(), 2);
        assert_eq!(state.items[0].id, "dyn:chrome.exe");
        assert_eq!(state.items[1].id, "dyn:code.exe");
    }

    #[test]
    fn only_show_minimized_hides_active_unpinned_windows_and_shows_minimized() {
        let mut cfg = DockConfig::default();
        cfg.dock.only_show_minimized = true;
        let mut state = DockState::new(cfg);
        state.apply(DockEvent::WindowsSynced(vec![
            WindowInfo {
                hwnd: 1,
                process_id: 10,
                title: "Active Browser".into(),
                executable_path: r"C:\Apps\chrome.exe".into(),
                is_foreground: true,
                is_minimized: false,
            },
            WindowInfo {
                hwnd: 2,
                process_id: 20,
                title: "Minimized Editor".into(),
                executable_path: r"C:\Apps\Code.exe".into(),
                is_foreground: false,
                is_minimized: true,
            },
        ]));
        assert_eq!(state.items.len(), 1);
        assert_eq!(state.items[0].id, "dyn:code.exe");
    }

    #[test]
    fn minimized_filter_is_independent_of_window_order() {
        let mut state = DockState::new(DockConfig::default());
        state.config.dock.only_show_minimized = true;
        let window = |hwnd| WindowInfo {
            hwnd, process_id: 10, title: "Browser".into(), executable_path: "chrome.exe".into(),
            is_foreground: hwnd == 1, is_minimized: hwnd == 2,
        };
        for pair in [[1, 2], [2, 1]] {
            state.apply(DockEvent::WindowsSynced(pair.map(window).to_vec()));
            assert_eq!(state.items[0].windows, vec![window(2)]);
        }
    }

    #[test]
    fn maximized_app_collapses_dock_to_wake_pill_and_click_wakes_it() {
        let mut state = DockState::new(DockConfig::default());
        assert_eq!(state.visibility, DockVisibility::Visible);

        assert!(state.apply(DockEvent::MaximizedChanged(true)));
        assert_eq!(state.visibility, DockVisibility::WakePill);
        assert!(state.is_wake_pill_mode());
        assert!(state.is_hidden());

        assert!(state.apply(DockEvent::WakeBarClicked));
        assert_eq!(state.visibility, DockVisibility::Visible);
        assert!(!state.is_hidden());

        assert!(state.apply(DockEvent::PointerLeft));
        assert_eq!(state.visibility, DockVisibility::WakePill);

        assert!(state.apply(DockEvent::MaximizedChanged(false)));
        assert_eq!(state.visibility, DockVisibility::Visible);
    }

    #[test]
    fn fullscreen_wake_survives_auto_hide_and_respects_manual_hide() {
        let mut state = DockState::new(DockConfig::default());
        state.config.dock.auto_hide = true;
        state.apply(DockEvent::MaximizedChanged(true));
        state.apply(DockEvent::FullscreenChanged(true));
        assert!(state.is_wake_pill_mode());
        assert!(state.apply(DockEvent::WakeBarClicked));
        assert_eq!(state.visibility, DockVisibility::Visible);
        state.apply(DockEvent::PointerLeft);
        assert!(state.is_wake_pill_mode());
        state.apply(DockEvent::ToggleManualHide);
        assert_eq!(state.visibility, DockVisibility::ManuallyHidden);
        assert!(!state.apply(DockEvent::WakeBarClicked));
        state.apply(DockEvent::ToggleManualHide);
        state.config.dock.hide_on_maximized = false;
        state.recompute_visibility();
        assert_eq!(state.visibility, DockVisibility::FullscreenHidden);
    }

    #[test]
    fn reorder_pinned_updates_items_and_config() {
        let mut state = DockState::new(test_config_with_pins(false));
        assert!(state.apply(DockEvent::ReorderPinned { from: 0, to: 2 }));
        assert_eq!(state.items[2].id, "explorer");
        assert_eq!(state.config.pinned_apps[2].id, "explorer");
    }

    #[test]
    fn pin_dropped_shortcut_adds_pinned_item() {
        let mut state = DockState::new(test_config_with_pins(false));
        let changed = state.apply(DockEvent::PinDroppedFile {
            path: r"C:\Users\Public\Desktop\Spotify.lnk".into(),
        });
        assert!(changed);
        assert_eq!(state.pinned_count(), 4);
        assert_eq!(state.items[3].name, "Spotify");
    }

    #[test]
    fn drag_activates_after_threshold_and_clears_preview() {
        let mut state = DockState::new(test_config_with_pins(false));
        state.apply(DockEvent::PointerDown {
            item_index: 0,
            x: 100.0,
        });
        state.apply(DockEvent::PointerMoved { x: 104.0, y: 80.0 });
        assert!(!state.drag.unwrap().is_dragging);

        state.apply(DockEvent::PointerMoved { x: 112.0, y: 80.0 });
        assert!(state.drag.unwrap().is_dragging);
        assert!(state.hover_preview.is_none());
    }

    #[test]
    fn hover_over_running_item_populates_dwm_preview_state() {
        let mut state = DockState::new(test_config_with_pins(false));
        state.apply(DockEvent::WindowsSynced(vec![WindowInfo {
            hwnd: 777,
            process_id: 42,
            title: "PowerShell".into(),
            executable_path: "wt.exe".into(),
            is_foreground: true,
            is_minimized: false,
        }]));
        state.apply(DockEvent::HoveredItemChanged {
            item_index: Some(1),
            anchor_x: 500.0,
            anchor_y: 980.0,
        });
        let preview = state.hover_preview.expect("preview should populate");
        assert_eq!(preview.item_index, 1);
        assert_eq!(preview.windows[0].hwnd, 777);
    }

    #[test]
    fn pointer_left_clears_all_hover_preview_and_drag_state() {
        let mut state = DockState::new(test_config_with_pins(false));
        state.apply(DockEvent::WindowsSynced(vec![WindowInfo {
            hwnd: 777,
            process_id: 42,
            title: "PowerShell".into(),
            executable_path: "wt.exe".into(),
            is_foreground: true,
            is_minimized: false,
        }]));
        state.apply(DockEvent::PointerMoved { x: 500.0, y: 100.0 });
        state.apply(DockEvent::HoveredItemChanged {
            item_index: Some(1),
            anchor_x: 500.0,
            anchor_y: 80.0,
        });
        state.apply(DockEvent::PointerDown {
            item_index: 1,
            x: 500.0,
        });

        assert!(state.apply(DockEvent::PointerLeft));
        assert!(state.pointer_pos.is_none());
        assert!(state.hovered_item.is_none());
        assert!(state.hover_preview.is_none());
        assert!(state.drag.is_none());
    }

    #[test]
    fn pin_and_unpin_running_apps_keep_pinned_prefix_aligned_with_config() {
        let mut state = DockState::new(test_config_with_pins(false));
        state.apply(DockEvent::WindowsSynced(vec![
            WindowInfo {
                hwnd: 1,
                process_id: 10,
                title: "Explorer".into(),
                executable_path: r"C:\Windows\explorer.exe".into(),
                is_foreground: false,
                is_minimized: false,
            },
            WindowInfo {
                hwnd: 2,
                process_id: 20,
                title: "Code".into(),
                executable_path: r"C:\Tools\Code.exe".into(),
                is_foreground: true,
                is_minimized: false,
            },
            WindowInfo {
                hwnd: 3,
                process_id: 30,
                title: "Spotify".into(),
                executable_path: r"C:\Tools\Spotify.exe".into(),
                is_foreground: false,
                is_minimized: false,
            },
        ]));

        // Unpin running Explorer (index 0): it must move past the pinned prefix.
        assert!(state.apply(DockEvent::UnpinApp {
            id: "explorer".into()
        }));
        // Pin running Spotify (was after Code): it must move into the pinned prefix.
        assert!(state.apply(DockEvent::PinApp(PinnedAppConfig {
            id: "spotify".into(),
            name: "Spotify".into(),
            executable: r"C:\Tools\Spotify.exe".into(),
            args: Vec::new(),
            custom_icon: None,
        })));

        let pinned_count = state.pinned_count();
        assert_eq!(pinned_count, state.config.pinned_apps.len());
        for i in 0..pinned_count {
            assert!(state.items[i].pinned);
            assert_eq!(state.items[i].id, state.config.pinned_apps[i].id);
        }
        for i in pinned_count..state.items.len() {
            assert!(!state.items[i].pinned);
        }
    }

    #[test]
    fn running_app_order_stays_fixed_when_focus_changes_until_manual_drag() {
        let mut state = DockState::new(DockConfig::default());
        let wechat = WindowInfo {
            hwnd: 1,
            process_id: 10,
            title: "微信".into(),
            executable_path: r"C:\Apps\WeChat.exe".into(),
            is_foreground: true,
            is_minimized: false,
        };
        let chrome = WindowInfo {
            hwnd: 2,
            process_id: 20,
            title: "Google Chrome".into(),
            executable_path: r"C:\Apps\chrome.exe".into(),
            is_foreground: false,
            is_minimized: false,
        };
        state.apply(DockEvent::WindowsSynced(vec![wechat.clone(), chrome.clone()]));
        assert_eq!(state.items[0].id, "dyn:wechat.exe");
        assert_eq!(state.items[1].id, "dyn:chrome.exe");

        // When Chrome becomes foreground, EnumWindows reports Chrome before WeChat;
        // Dock icon positions must NOT jump around automatically!
        let mut chrome_fg = chrome;
        chrome_fg.is_foreground = true;
        let mut wechat_bg = wechat;
        wechat_bg.is_foreground = false;
        state.apply(DockEvent::WindowsSynced(vec![chrome_fg, wechat_bg]));
        assert_eq!(state.items[0].id, "dyn:wechat.exe");
        assert_eq!(state.items[1].id, "dyn:chrome.exe");

        // Manual drag reorder moves Chrome ahead of WeChat and persists across future syncs.
        assert!(state.apply(DockEvent::ReorderPinned { from: 1, to: 0 }));
        assert_eq!(state.items[0].id, "dyn:chrome.exe");
        assert_eq!(state.items[1].id, "dyn:wechat.exe");
    }

    #[test]
    fn parses_unread_badges_from_chat_window_titles() {
        assert_eq!(parse_unread_badge("(3) Discord"), Some(3));
        assert_eq!(parse_unread_badge("Telegram (12)"), Some(12));
        assert_eq!(parse_unread_badge("微信（5）"), Some(5));
        assert_eq!(parse_unread_badge("[99+] Slack"), Some(99));
        assert_eq!(parse_unread_badge("Visual Studio Code"), None);
        assert_eq!(parse_unread_badge("(0) Empty"), None);
        assert_eq!(parse_unread_badge("Release (20260)"), None);
    }

    #[test]
    fn drag_survives_removal_of_neighbor_and_cancels_on_close() {
        let mut state = DockState::new(test_config_with_pins(false));
        let win = |hwnd| WindowInfo {
            hwnd, process_id: 10, title: "(2) Chat".into(), executable_path: format!("{hwnd}.exe"),
            is_foreground: false, is_minimized: false,
        };
        state.apply(DockEvent::WindowsSynced(vec![win(1), win(2), win(3)]));
        assert!(!state.apply(DockEvent::ReorderPinned { from: 2, to: 3 }));
        assert!(!state.apply(DockEvent::ReorderPinned { from: 3, to: usize::MAX }));
        state.apply(DockEvent::PointerDown { item_index: 4, x: 0.0 });
        state.apply(DockEvent::PointerMoved { x: 20.0, y: 0.0 });
        state.apply(DockEvent::WindowsSynced(vec![win(3), win(2)]));
        assert_eq!(state.drag.unwrap().item_index, 3);
        assert!(state.apply(DockEvent::ReorderPinned { from: 3, to: 4 }));
        state.apply(DockEvent::WindowsSynced(vec![win(2), win(3), win(4)]));
        assert_eq!(state.items[4].windows[0].hwnd, 2);
        assert_eq!(state.items[4].unread_badge, Some(2));
        state.apply(DockEvent::WindowsSynced(vec![win(4), win(3)]));
        assert!(state.drag.is_none());
        assert_eq!(state.items[4].windows[0].hwnd, 4);
    }

    #[test]
    fn badges_require_a_title_and_valid_brackets() {
        for title in ["(3)", "QQ [3)", "微信（+）", "Slack (12x)", "x (99999)"] {
            assert_eq!(parse_unread_badge(title), None);
        }
    }

    #[test]
    fn sync_cancels_preview_when_the_source_is_replaced() {
        let mut state = DockState::new(DockConfig::default());
        let window = |hwnd| WindowInfo {
            hwnd, process_id: 42, title: "Browser".into(), executable_path: "browser.exe".into(),
            is_foreground: true, is_minimized: false,
        };
        state.apply(DockEvent::WindowsSynced(vec![window(1)]));
        state.apply(DockEvent::HoveredItemChanged {
            item_index: Some(0), anchor_x: 1.0, anchor_y: 2.0,
        });
        state.apply(DockEvent::WindowsSynced(vec![window(1)]));
        assert!(state.hover_preview.is_some());
        state.apply(DockEvent::WindowsSynced(vec![window(2)]));
        assert!(state.hover_preview.is_none());
        assert_eq!(state.hovered_item, Some(0));
    }

    #[test]
    fn sync_keeps_hover_when_z_order_changes_the_first_window() {
        let mut state = DockState::new(DockConfig::default());
        let window = |hwnd, foreground| WindowInfo {
            hwnd,
            process_id: 42,
            title: "Browser".into(),
            executable_path: "browser.exe".into(),
            is_foreground: foreground,
            is_minimized: false,
        };
        state.apply(DockEvent::WindowsSynced(vec![window(1, true), window(2, false)]));
        state.apply(DockEvent::HoveredItemChanged {
            item_index: Some(0),
            anchor_x: 1.0,
            anchor_y: 2.0,
        });
        state.apply(DockEvent::WindowsSynced(vec![window(2, true), window(1, false)]));
        assert_eq!(state.hovered_item, Some(0));
        assert!(state.hover_preview.is_some());
        assert_eq!(state.hover_preview.as_ref().unwrap().windows[0].hwnd, 2);
    }
}
