use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Local 24-hour clock & date widget rendered directly via DirectWrite (`HH:MM` + `YYYY/MM/DD`),
/// matching Windows 11's native taskbar clock format and opening Notification Center & Calendar on click.
#[derive(Debug, Default)]
pub struct ClockWidget {
    last_key: Option<(u16, u8, u8, u8, u8)>,
    formatted_time: String,
    formatted_date: String,
}

impl Widget for ClockWidget {
    fn id(&self) -> &'static str {
        "clock"
    }

    fn title(&self) -> &'static str {
        "时间与日期"
    }

    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn update(&mut self, ctx: &WidgetContext) -> bool {
        let (year, month, day, hour, minute) = if let Some(lc) = ctx.local_clock {
            (lc.year, lc.month, lc.day, lc.hour, lc.minute)
        } else {
            let local_secs = (ctx.now_unix_secs.min(i64::MAX as u64) as i64).saturating_add(ctx.utc_offset_secs as i64);
            let secs_in_day = local_secs.rem_euclid(86_400);
            let h = (secs_in_day / 3_600) as u8;
            let m = ((secs_in_day % 3_600) / 60) as u8;
            (0, 0, 0, h, m)
        };

        let key = (year, month, day, hour, minute);
        if self.last_key == Some(key) {
            return false;
        }
        self.last_key = Some(key);
        self.formatted_time = format!("{:02}:{:02}", hour, minute);
        self.formatted_date = if year == 0 { String::new() } else {
            format!("{year:04}/{month:02}/{day:02}")
        };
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
            preferred_width: 74.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::OpenNotificationCenter
    }
}
