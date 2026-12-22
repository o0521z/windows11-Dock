#![forbid(unsafe_code)]

//! `dock-core` holds all platform-independent, 100% Safe Rust logic:
//! - Configuration schema and TOML loading/saving
//! - Decoded premultiplied BGRA icon bitmaps and cache
//! - macOS-style magnification curves, spring physics, and 3-zone layout solver
//! - Dock state machine (pinned apps, running windows, visibility, drag reorder, hover preview, file drop)
//! - Fuzzy quick-search engine for apps, windows, and built-in commands
//! - Widget trait abstraction and render-primitive model
//! - IPC schema reserved for `dock-watchdog` and optional external Hook Helpers

pub mod config;
pub mod icon;
pub mod ipc;
pub mod physics;
pub mod search;
pub mod state;
pub mod widget;

pub use config::{
    AppearanceConfig, DockConfig, DockPosition, MagnificationConfig, MultiMonitorMode,
    PinnedAppConfig, ThemePreset,
};
pub use icon::{IconBitmap, IconCache};
pub use ipc::{IpcMessage, PIPE_NAME};
pub use physics::{
    BlockRect, DockLayoutFrame, ItemLayout, MagnificationEngine, Spring1D, WidgetLayout,
};
pub use search::{search_dock, search_spotlight, IndexedEntry, SearchCategory, SearchIndex, SearchResult, SearchResultKind};
pub use state::{
    ContextMenuAction, DockEvent, DockItem, DockState, DockVisibility, DragState,
    HoverPreviewState, WindowInfo,
};
pub use widget::{
    LocalClock, NowPlayingInfo, SystemMetrics, Widget, WidgetAction, WidgetContext,
    WidgetRenderModel, WidgetZone,
};

