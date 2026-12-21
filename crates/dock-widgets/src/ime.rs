use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Windows 11 Input Method (IME) indicator widget (`中` / `英` / `日` / `韩`).
/// Clicking opens the native Windows 11 Input Method / Language Switcher flyout.
#[derive(Debug, Default)]
pub struct ImeWidget {
    label: String,
}

impl Widget for ImeWidget {
    fn id(&self) -> &'static str {
        "ime"
    }

    fn title(&self) -> &'static str {
        "输入法"
    }

    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_millis(500))
    }

    fn update(&mut self, ctx: &WidgetContext) -> bool {
        let next = ctx
            .ime_label
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("中");
        if self.label == next {
            return false;
        }
        self.label.clear();
        self.label.push_str(next);
        true
    }

    fn render_model(&self) -> WidgetRenderModel {
        WidgetRenderModel {
            widget_id: self.id().to_string(),
            primary_text: if self.label.is_empty() {
                "中".to_string()
            } else {
                self.label.clone()
            },
            secondary_text: None,
            preferred_width: 34.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::OpenInputMethodSwitcher
    }
}
