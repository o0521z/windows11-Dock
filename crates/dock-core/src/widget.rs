use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Which dock group a widget belongs to (Astradock-style 3-zone layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetZone {
    Left,
    Center,
    Right,
}

/// Real-time OS resource metrics supplied by `dock-win32` (or mocked in unit tests).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SystemMetrics {
    pub cpu_percent: f32,
    pub ram_percent: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
}

/// Local calendar clock snapshot supplied by `dock-win32::GetLocalTime` (or fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClock {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    /// `0 = Sun, 1 = Mon, ..., 6 = Sat`
    pub weekday: u8,
}

impl Default for LocalClock {
    fn default() -> Self {
        Self {
            year: 2026,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            weekday: 1,
        }
    }
}

/// Platform-agnostic visual representation returned by a widget so `dock-render`
/// can paint it natively with Direct2D / DirectWrite without any WebView.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetRenderModel {
    pub widget_id: String,
    pub primary_text: String,
    pub secondary_text: Option<String>,
    pub preferred_width: f32,
    pub badge_count: Option<u32>,
}

/// Actions emitted when the user clicks or scrolls on a widget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WidgetAction {
    None,
    TogglePopup { widget_id: String },
    OpenStartMenu,
    OpenWindowsSearch,
    ToggleTrayOverflow,
    TriggerPixPinScreenshot,
    OpenInputMethodSwitcher,
    OpenNotificationCenter,
    MediaPlayPause,
    VolumeMuteToggle,
    VolumeStep { delta: i32 },
    RunCommand { program: String, args: Vec<String> },
    RequestRefresh,
}

/// Live media playback metadata read from Windows WinRT SMTC (`GlobalSystemMediaTransportControls`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NowPlayingInfo {
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
}

/// Read-only context passed into widgets on update.
#[derive(Debug, Clone, Default)]
pub struct WidgetContext {
    pub now_unix_secs: u64,
    pub utc_offset_secs: i32,
    pub local_clock: Option<LocalClock>,
    pub ime_label: Option<String>,
    pub metrics: SystemMetrics,
    pub now_playing: Option<NowPlayingInfo>,
}

/// Extension trait for all dock widgets (clock, media, CPU/RAM, volume, tray, AI limits, etc.).
pub trait Widget: Send + Sync {
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;

    /// Suggested minimum polling interval. Return `None` for purely event-driven widgets.
    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    /// Updates internal widget data. Returns `true` if visual output changed.
    fn update(&mut self, ctx: &WidgetContext) -> bool;

    /// Produces the lightweight render model drawn on the dock surface.
    fn render_model(&self) -> WidgetRenderModel;

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::TogglePopup {
            widget_id: self.id().to_string(),
        }
    }

    fn on_scroll(&mut self, _delta: i32) -> WidgetAction {
        WidgetAction::None
    }
}
