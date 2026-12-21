use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Native Windows 11 4-pane blue Start button rendered directly via Direct2D.
#[derive(Debug, Default)]
pub struct StartWidget;

impl Widget for StartWidget {
    fn id(&self) -> &'static str {
        "start"
    }

    fn title(&self) -> &'static str {
        "开始"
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
            primary_text: String::new(),
            secondary_text: None,
            preferred_width: 44.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::OpenStartMenu
    }
}
