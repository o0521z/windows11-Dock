use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse TOML config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize TOML config: {0}")]
    Serialize(#[from] toml::ser::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockPosition {
    Bottom,
    Left,
    Right,
    Top,
}

impl Default for DockPosition {
    fn default() -> Self {
        Self::Bottom
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    GlassDark,
    GlassLight,
    MonolithDark,
    MonolithLight,
}

impl ThemePreset {
    pub fn next(self) -> Self {
        match self {
            Self::GlassDark => Self::GlassLight,
            Self::GlassLight => Self::MonolithDark,
            Self::MonolithDark => Self::MonolithLight,
            Self::MonolithLight => Self::GlassDark,
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, Self::GlassDark | Self::MonolithDark)
    }

    pub fn is_glass(self) -> bool {
        matches!(self, Self::GlassDark | Self::GlassLight)
    }
}

impl Default for ThemePreset {
    fn default() -> Self {
        Self::GlassDark
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultiMonitorMode {
    PrimaryOnly,
    FollowCursor,
}

impl Default for MultiMonitorMode {
    fn default() -> Self {
        Self::FollowCursor
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockSettings {
    pub position: DockPosition,
    pub multi_monitor_mode: MultiMonitorMode,
    pub hide_native_taskbar: bool,
    pub reserve_work_area: bool,
    pub auto_hide: bool,
    pub hide_on_fullscreen: bool,
    pub start_with_windows: bool,
    pub icon_size: f32,
    pub icon_spacing: f32,
    pub padding_x: f32,
    pub padding_y: f32,
    pub bottom_margin: f32,
    pub corner_radius: f32,
}

impl Default for DockSettings {
    fn default() -> Self {
        Self {
            position: DockPosition::Bottom,
            multi_monitor_mode: MultiMonitorMode::FollowCursor,
            hide_native_taskbar: true,
            reserve_work_area: true,
            auto_hide: false,
            hide_on_fullscreen: true,
            start_with_windows: false,
            icon_size: 48.0,
            icon_spacing: 10.0,
            padding_x: 14.0,
            padding_y: 8.0,
            bottom_margin: 10.0,
            corner_radius: 18.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MagnificationConfig {
    pub enabled: bool,
    pub max_scale: f32,
    pub sigma: f32,
    pub spring_stiffness: f32,
    pub spring_damping: f32,
}

impl Default for MagnificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_scale: 1.65,
            sigma: 88.0,
            spring_stiffness: 280.0,
            spring_damping: 26.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub theme: ThemePreset,
    pub acrylic_backdrop: bool,
    pub separate_blocks: bool,
    pub background_opacity: f32,
    pub border_opacity: f32,
    pub show_running_indicator: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme: ThemePreset::GlassDark,
            acrylic_backdrop: true,
            separate_blocks: false,
            background_opacity: 0.72,
            border_opacity: 0.18,
            show_running_indicator: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedAppConfig {
    pub id: String,
    pub name: String,
    pub executable: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub custom_icon: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetsConfig {
    pub left: Vec<String>,
    pub right: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub dock: DockSettings,
    pub magnification: MagnificationConfig,
    pub appearance: AppearanceConfig,
    pub pinned_apps: Vec<PinnedAppConfig>,
    pub widgets: WidgetsConfig,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            dock: DockSettings::default(),
            magnification: MagnificationConfig::default(),
            appearance: AppearanceConfig::default(),
            pinned_apps: vec![
                PinnedAppConfig {
                    id: "explorer".into(),
                    name: "File Explorer".into(),
                    executable: r"C:\Windows\explorer.exe".into(),
                    args: Vec::new(),
                    custom_icon: None,
                },
                PinnedAppConfig {
                    id: "terminal".into(),
                    name: "Windows Terminal".into(),
                    executable: "wt.exe".into(),
                    args: Vec::new(),
                    custom_icon: None,
                },
                PinnedAppConfig {
                    id: "edge".into(),
                    name: "Microsoft Edge".into(),
                    executable: "msedge.exe".into(),
                    args: Vec::new(),
                    custom_icon: None,
                },
            ],
            widgets: WidgetsConfig {
                left: vec!["sysmon".into()],
                right: vec!["media".into(), "volume".into(), "tray".into(), "clock".into()],
            },
        }
    }
}

impl DockConfig {
    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let content = fs::read_to_string(path)?;
        let cfg: Self = toml::from_str(&content)?;
        Ok(cfg)
    }

    pub fn load_or_default(path: &Path) -> Self {
        Self::load_from_path(path).unwrap_or_default()
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let content = toml::to_string_pretty(self)?;
        fs::write(path, content)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_default_config_toml() {
        let cfg = DockConfig::default();
        let serialized = toml::to_string_pretty(&cfg).expect("serialize");
        let parsed: DockConfig = toml::from_str(&serialized).expect("deserialize");
        assert_eq!(parsed.dock.position, DockPosition::Bottom);
        assert_eq!(parsed.pinned_apps.len(), 3);
        assert_eq!(parsed.widgets.left, vec!["sysmon"]);
        assert_eq!(parsed.widgets.right, vec!["media", "volume", "tray", "clock"]);
    }
}

