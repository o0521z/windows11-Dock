use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Local 24-hour clock & date widget rendered directly via DirectWrite.
#[derive(Debug, Default)]
pub struct ClockWidget {
    last_key: Option<(u8, u8, u8)>,
    formatted_time: String,
    formatted_date: String,
}

impl Widget for ClockWidget {
    fn id(&self) -> &'static str {
        "clock"
    }

    fn title(&self) -> &'static str {
        "Clock"
    }

    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn update(&mut self, ctx: &WidgetContext) -> bool {
        let (hour, minute, day, weekday) = if let Some(lc) = ctx.local_clock {
            (lc.hour, lc.minute, lc.day, lc.weekday)
        } else {
            let local_secs = ctx.now_unix_secs as i64 + ctx.utc_offset_secs as i64;
            let secs_in_day = local_secs.rem_euclid(86_400);
            let h = (secs_in_day / 3_600) as u8;
            let m = ((secs_in_day % 3_600) / 60) as u8;
            (h, m, 1, 1)
        };

        let key = (hour, minute, day);
        if self.last_key == Some(key) {
            return false;
        }
        self.last_key = Some(key);
        self.formatted_time = format!("{:02}:{:02}", hour, minute);
        let wd = WEEKDAYS.get(weekday as usize).copied().unwrap_or("Mon");
        self.formatted_date = format!("{} {:02}", wd, day);
        true
    }

    fn render_model(&self) -> WidgetRenderModel {
        WidgetRenderModel {
            widget_id: self.id().to_string(),
            primary_text: if self.formatted_time.is_empty() {
                "--:--".to_string()
            } else {
                self.formatted_time.clone()
            },
            secondary_text: if self.formatted_date.is_empty() {
                None
            } else {
                Some(self.formatted_date.clone())
            },
            preferred_width: 62.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::OpenNotificationCenter
    }
}

