#![forbid(unsafe_code)]

//! Built-in 100% Safe Rust widgets for the 3-zone dock bar.

pub mod clock;
pub mod ime;
pub mod media;
pub mod pixpin;
pub mod search;
pub mod start;
pub mod sysmon;
pub mod tray;
pub mod volume;

use dock_core::Widget;

pub use clock::ClockWidget;
pub use ime::ImeWidget;
pub use media::MediaWidget;
pub use pixpin::PixPinWidget;
pub use search::SearchWidget;
pub use start::StartWidget;
pub use sysmon::SystemMonitorWidget;
pub use tray::TrayWidget;
pub use volume::VolumeWidget;

/// Creates a widget instance by config ID (`"start"`, `"search"`, `"tray"`, `"pixpin"`, `"ime"`, `"clock"`, `"sysmon"`, `"media"`, `"volume"`).
pub fn create_widget(id: &str) -> Option<Box<dyn Widget>> {
    match id {
        "start" => Some(Box::new(StartWidget)),
        "search" => Some(Box::new(SearchWidget)),
        "tray" => Some(Box::new(TrayWidget)),
        "pixpin" => Some(Box::new(PixPinWidget)),
        "ime" => Some(Box::new(ImeWidget::default())),
        "clock" => Some(Box::new(ClockWidget::default())),
        "sysmon" => Some(Box::new(SystemMonitorWidget::default())),
        "media" => Some(Box::new(MediaWidget::default())),
        "volume" => Some(Box::new(VolumeWidget::default())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dock_core::{LocalClock, NowPlayingInfo, SystemMetrics, WidgetAction, WidgetContext};

    #[test]
    fn creates_and_updates_clock_and_sysmon_widgets() {
        let mut clock = create_widget("clock").expect("clock exists");
        let changed = clock.update(&WidgetContext {
            now_unix_secs: 1_700_000_000,
            utc_offset_secs: 8 * 3600,
            local_clock: Some(LocalClock {
                year: 2026,
                month: 12,
                day: 21,
                hour: 23,
                minute: 17,
                weekday: 1,
            }),
            ime_label: Some("英".into()),
            metrics: SystemMetrics::default(),
            now_playing: None,
        });
        assert!(changed);
        let cm = clock.render_model();
        assert_eq!(cm.primary_text, "23:17");
        assert_eq!(cm.secondary_text.as_deref(), Some("2026/12/21"));
        assert_eq!(clock.on_click(), WidgetAction::OpenNotificationCenter);

        let mut ime = create_widget("ime").expect("ime exists");
        assert!(ime.update(&WidgetContext {
            ime_label: Some("英".into()),
            ..Default::default()
        }));
        assert_eq!(ime.render_model().primary_text, "英");
        assert_eq!(ime.on_click(), WidgetAction::OpenInputMethodSwitcher);

        let mut sysmon = create_widget("sysmon").expect("sysmon exists");
        assert!(sysmon.update(&WidgetContext {
            metrics: SystemMetrics {
                cpu_percent: 23.4,
                ram_percent: 61.8,
                ram_used_gb: 19.8,
                ram_total_gb: 32.0,
            },
            ..Default::default()
        }));
        let sm = sysmon.render_model();
        assert_eq!(sm.primary_text, "CPU 23%");
        assert_eq!(sm.secondary_text.as_deref(), Some("RAM 62%"));
    }

    #[test]
    fn media_widget_renders_live_smtc_metadata_and_truncates_utf8_safely() {
        let mut media = create_widget("media").expect("media exists");
        assert!(media.update(&WidgetContext {
            now_playing: Some(NowPlayingInfo {
                title: "夜曲 (Nocturne in E-Flat Major)".into(),
                artist: "周杰伦 Jay Chou".into(),
                is_playing: true,
            }),
            ..Default::default()
        }));
        let m = media.render_model();
        assert!(m.primary_text.starts_with("⏸ "));
        assert!(m.primary_text.ends_with('…'));
        assert_eq!(m.preferred_width, 112.0);
        assert_eq!(media.on_click(), WidgetAction::MediaPlayPause);

        let mut vol = create_widget("volume").expect("volume exists");
        assert_eq!(vol.on_click(), WidgetAction::VolumeMuteToggle);
        assert_eq!(vol.on_scroll(120), WidgetAction::VolumeStep { delta: 1 });
        assert_eq!(vol.on_scroll(-120), WidgetAction::VolumeStep { delta: -1 });

        let mut tray = create_widget("tray").expect("tray exists");
        assert_eq!(tray.on_click(), WidgetAction::ToggleTrayOverflow);

        let mut pixpin = create_widget("pixpin").expect("pixpin exists");
        assert_eq!(pixpin.on_click(), WidgetAction::TriggerPixPinScreenshot);

        let mut start = create_widget("start").expect("start exists");
        assert_eq!(start.on_click(), WidgetAction::OpenStartMenu);

        let mut search = create_widget("search").expect("search exists");
        assert_eq!(search.on_click(), WidgetAction::OpenWindowsSearch);
    }
}

#[test]
fn transient_focus_loss_keeps_last_input_mode() {
    let mut ime = ImeWidget::default();
    let mut ctx = dock_core::WidgetContext::default();
    ctx.ime_label = Some("日".into());
    assert!(ime.update(&ctx));
    ctx.ime_label = None;
    assert!(!ime.update(&ctx));
    assert_eq!(ime.render_model().primary_text, "日");
}
