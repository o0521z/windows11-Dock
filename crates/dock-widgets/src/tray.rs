use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Hidden system tray icons (`▲`) expand button matching Windows 11's native overflow chevron.
#[derive(Debug, Default)]
pub struct TrayWidget;

impl Widget for TrayWidget {
    fn id(&self) -> &'static str {
        "tray"
    }

    fn title(&self) -> &'static str {
        "隐藏的图标"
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
            primary_text: "▲".to_string(),
            secondary_text: None,
            preferred_width: 38.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::ToggleTrayOverflow
    }
}
