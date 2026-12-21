use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Volume quick-control widget: click toggles mute, mouse wheel steps system volume up/down.
#[derive(Debug, Default)]
pub struct VolumeWidget {
    muted: bool,
}

impl Widget for VolumeWidget {
    fn id(&self) -> &'static str {
        "volume"
    }

    fn title(&self) -> &'static str {
        "Volume"
    }

    fn refresh_interval(&self) -> Option<Duration> {
        None
    }

    fn update(&mut self, _ctx: &WidgetContext) -> bool {
        false
    }

    fn render_model(&self) -> WidgetRenderModel {
        WidgetRenderModel {
            widget_id: self.id().to_string(),
            primary_text: if self.muted { "Muted" } else { "Vol" }.to_string(),
            secondary_text: Some("Scroll".to_string()),
            preferred_width: 52.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        self.muted = !self.muted;
        WidgetAction::VolumeMuteToggle
    }

    fn on_scroll(&mut self, delta: i32) -> WidgetAction {
        if delta == 0 {
            WidgetAction::None
        } else {
            self.muted = false;
            WidgetAction::VolumeStep {
                delta: if delta > 0 { 1 } else { -1 },
            }
        }
    }
}

