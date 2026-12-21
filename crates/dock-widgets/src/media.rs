use dock_core::{NowPlayingInfo, Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Live Now Playing media widget backed by Windows WinRT SMTC (`GlobalSystemMediaTransportControls`).
///
/// Displays the active track title and artist when a media session exists, and sends universal
/// `VK_MEDIA_PLAY_PAUSE` on click.
#[derive(Debug, Default)]
pub struct MediaWidget {
    current: Option<NowPlayingInfo>,
    fallback_playing: bool,
}

impl MediaWidget {
    fn truncate_chars(text: &str, max_chars: usize) -> String {
        let count = text.chars().count();
        if count <= max_chars {
            text.to_string()
        } else {
            let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
            out.push('…');
            out
        }
    }
}

impl Widget for MediaWidget {
    fn id(&self) -> &'static str {
        "media"
    }

    fn title(&self) -> &'static str {
        "Now Playing"
    }

    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn update(&mut self, ctx: &WidgetContext) -> bool {
        if self.current != ctx.now_playing {
            self.current = ctx.now_playing.clone();
            true
        } else {
            false
        }
    }

    fn render_model(&self) -> WidgetRenderModel {
        if let Some(np) = &self.current {
            if !np.title.is_empty() {
                let icon = if np.is_playing { "⏸" } else { "▶" };
                let primary = format!("{} {}", icon, Self::truncate_chars(&np.title, 12));
                let secondary = if np.artist.is_empty() {
                    Some("Now Playing".to_string())
                } else {
                    Some(Self::truncate_chars(&np.artist, 14))
                };
                return WidgetRenderModel {
                    widget_id: self.id().to_string(),
                    primary_text: primary,
                    secondary_text: secondary,
                    preferred_width: 112.0,
                    badge_count: None,
                };
            }
        }

        WidgetRenderModel {
            widget_id: self.id().to_string(),
            primary_text: if self.fallback_playing {
                "⏸ Pause"
            } else {
                "▶ Play"
            }
            .to_string(),
            secondary_text: Some("Media".to_string()),
            preferred_width: 62.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        if let Some(np) = &mut self.current {
            np.is_playing = !np.is_playing;
        } else {
            self.fallback_playing = !self.fallback_playing;
        }
        WidgetAction::MediaPlayPause
    }
}

