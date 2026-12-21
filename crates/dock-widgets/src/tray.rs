use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Hidden system tray icons (`^`) trigger widget so background apps remain accessible
/// after replacing the native Windows 11 taskbar.
#[derive(Debug, Default)]
pub struct TrayWidget;

impl Widget for TrayWidget {
    fn id(&self) -> &'static str {
        "tray"
    }

    fn title(&self) -> &'static str {
        "Hidden Icons"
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
            secondary_text: Some("Tray".to_string()),
            preferred_width: 44.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::ToggleTrayOverflow
    }
}
