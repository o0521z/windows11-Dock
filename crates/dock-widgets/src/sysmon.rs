use dock_core::{Widget, WidgetAction, WidgetContext, WidgetRenderModel};
use std::time::Duration;

/// Live CPU & RAM monitor widget (fed by zero-dependency Win32 `GetSystemTimes` + `GlobalMemoryStatusEx`).
#[derive(Debug, Default)]
pub struct SystemMonitorWidget {
    cpu_pct: u8,
    ram_pct: u8,
}

impl Widget for SystemMonitorWidget {
    fn id(&self) -> &'static str {
        "sysmon"
    }

    fn title(&self) -> &'static str {
        "CPU & RAM"
    }

    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1))
    }

    fn update(&mut self, ctx: &WidgetContext) -> bool {
        let next_cpu = ctx.metrics.cpu_percent.clamp(0.0, 100.0).round() as u8;
        let next_ram = ctx.metrics.ram_percent.clamp(0.0, 100.0).round() as u8;
        if next_cpu == self.cpu_pct && next_ram == self.ram_pct {
            return false;
        }
        self.cpu_pct = next_cpu;
        self.ram_pct = next_ram;
        true
    }

    fn render_model(&self) -> WidgetRenderModel {
        WidgetRenderModel {
            widget_id: self.id().to_string(),
            primary_text: format!("CPU {:>2}%", self.cpu_pct),
            secondary_text: Some(format!("RAM {:>2}%", self.ram_pct)),
            preferred_width: 72.0,
            badge_count: None,
        }
    }

    fn on_click(&mut self) -> WidgetAction {
        WidgetAction::RunCommand {
            program: "taskmgr.exe".to_string(),
            args: Vec::new(),
        }
    }
}

