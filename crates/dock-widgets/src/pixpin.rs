use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Quick screenshot button for PixPin (`[P]` viewfinder icon rendered natively in Direct2D).
#[derive(Debug, Default)]
pub struct PixPinWidget;

impl Widget for PixPinWidget {
    fn id(&self) -> &'static str {
        "pixpin"
    }

    fn title(&self) -> &'static str {
        "PixPin 截图"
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
            primary_text: "P".to_string(),
            secondary_text: None,
            preferred_width: 34.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::TriggerPixPinScreenshot
    }
}
