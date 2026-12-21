use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Rounded Windows 11 Search pill (`🔍 搜索`) rendered directly via Direct2D + DirectWrite.
#[derive(Debug, Default)]
pub struct SearchWidget;

impl Widget for SearchWidget {
    fn id(&self) -> &'static str {
        "search"
    }

    fn title(&self) -> &'static str {
        "搜索"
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
            primary_text: "搜索".to_string(),
            secondary_text: None,
            preferred_width: 96.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::OpenWindowsSearch
    }
}
