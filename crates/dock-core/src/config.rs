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
    pub only_show_minimized: bool,
    pub hide_on_maximized: bool,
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
            reserve_work_area: false,
            only_show_minimized: false,
            hide_on_maximized: true,
            auto_hide: false,
            hide_on_fullscreen: true,
            start_with_windows: false,
            icon_size: 44.0,
            icon_spacing: 10.0,
            padding_x: 14.0,
            padding_y: 9.0,
            bottom_margin: 8.0,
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
            max_scale: 1.18,
            sigma: 68.0,
            spring_stiffness: 340.0,
            spring_damping: 40.0,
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
    #[serde(default)]
    pub schema_version: u32,
    pub dock: DockSettings,
    pub magnification: MagnificationConfig,
    pub appearance: AppearanceConfig,
    pub pinned_apps: Vec<PinnedAppConfig>,
    pub widgets: WidgetsConfig,
}

impl DockConfig {
    pub const CURRENT_SCHEMA_VERSION: u32 = 6;
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            schema_version: Self::CURRENT_SCHEMA_VERSION,
            dock: DockSettings::default(),
            magnification: MagnificationConfig::default(),
            appearance: AppearanceConfig::default(),
            pinned_apps: Vec::new(),
            widgets: WidgetsConfig {
                left: vec!["start".into(), "search".into()],
                right: vec!["tray".into(), "pixpin".into(), "ime".into(), "clock".into()],
            },
        }
    }
}

impl DockConfig {
    pub fn load_from_path(path: &Path) -> Result<Self, ConfigError> {
        let content = fs::read_to_string(path)?;
        let mut cfg: Self = toml::from_str(&content)?;
        if cfg.schema_version < Self::CURRENT_SCHEMA_VERSION {
            let prev_version = cfg.schema_version;
            cfg.schema_version = Self::CURRENT_SCHEMA_VERSION;
            if prev_version < 2 {
                // Migrate legacy v1.0.0/v1.0.1 configs smoothly to the minimal layout.
                cfg.dock.reserve_work_area = false;
                cfg.dock.only_show_minimized = true;
                cfg.widgets.left = vec!["start".into(), "search".into()];
                cfg.widgets.right = vec!["tray".into()];
                let legacy_ids = ["explorer", "terminal", "edge"];
                if cfg
                    .pinned_apps
                    .iter()
                    .all(|p| legacy_ids.contains(&p.id.as_str()))
                {
                    cfg.pinned_apps.clear();
                }
            }
            if prev_version < 3 {
                cfg.dock.hide_on_maximized = true;
                cfg.dock.reserve_work_area = false;
            }
            if prev_version < 4 {
                cfg.dock.only_show_minimized = false;
            }
            if prev_version < 5 && cfg.widgets.right == ["tray"] {
                cfg.widgets.right =
                    vec!["tray".into(), "pixpin".into(), "ime".into(), "clock".into()];
            }
            if prev_version < 6 {
                // Migrate legacy bouncy factory defaults while preserving custom values.
                let m = &cfg.magnification;
                if (m.max_scale, m.sigma, m.spring_stiffness, m.spring_damping)
                    == (1.55, 88.0, 280.0, 26.0)
                {
                    let enabled = m.enabled;
                    cfg.magnification = MagnificationConfig {
                        enabled,
                        ..MagnificationConfig::default()
                    };
                }
            }
            let _ = cfg.save_to_path(path);
        }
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
        assert_eq!(parsed.schema_version, DockConfig::CURRENT_SCHEMA_VERSION);
        assert_eq!(parsed.dock.position, DockPosition::Bottom);
        assert!(!parsed.dock.only_show_minimized);
        assert!(!parsed.dock.reserve_work_area);
        assert!(parsed.pinned_apps.is_empty());
        assert_eq!(parsed.widgets.left, vec!["start", "search"]);
        assert_eq!(parsed.widgets.right, vec!["tray", "pixpin", "ime", "clock"]);
    }

    #[test]
    fn migrates_unversioned_config_once_and_keeps_manual_pins() {
        let path = std::env::temp_dir().join(format!("dock-{}-migration.toml", std::process::id()));
        fs::write(
            &path,
            r#"
            [dock]
            reserve_work_area = true
            [widgets]
            left = ["sysmon"]
            right = ["clock"]
            [[pinned_apps]]
            id = "pin:editor"
            name = "Editor"
            executable = "editor.exe"
        "#,
        )
        .unwrap();
        let mut cfg = DockConfig::load_from_path(&path).unwrap();
        assert!(!cfg.dock.reserve_work_area);
        assert_eq!(cfg.widgets.left, ["start", "search"]);
        assert_eq!(cfg.widgets.right, ["tray", "pixpin", "ime", "clock"]);
        assert_eq!(cfg.pinned_apps[0].id, "pin:editor");
        assert!(!cfg.dock.only_show_minimized);
        assert!(fs::read_to_string(&path)
            .unwrap()
            .contains("schema_version = 6"));
        cfg.dock.reserve_work_area = true;
        cfg.save_to_path(&path).unwrap();
        assert!(
            DockConfig::load_from_path(&path)
                .unwrap()
                .dock
                .reserve_work_area
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn schema_three_migrates_once_and_respects_later_opt_in() {
        let path = std::env::temp_dir().join(format!("dock-{}-v3.toml", std::process::id()));
        fs::write(
            &path,
            "schema_version = 3\n[dock]\nonly_show_minimized = true",
        )
        .unwrap();
        let mut cfg = DockConfig::load_from_path(&path).unwrap();
        assert!(!cfg.dock.only_show_minimized);
        cfg.dock.only_show_minimized = true;
        cfg.save_to_path(&path).unwrap();
        assert!(
            DockConfig::load_from_path(&path)
                .unwrap()
                .dock
                .only_show_minimized
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn schema_four_expands_only_the_default_right_side_once() {
        let path = std::env::temp_dir().join(format!("dock-{}-v4.toml", std::process::id()));
        for right in [vec!["tray"], vec!["clock", "volume"], vec![]] {
            fs::write(
                &path,
                format!("schema_version = 4\n[widgets]\nleft = ['media']\nright = {right:?}"),
            )
            .unwrap();
            let mut cfg = DockConfig::load_from_path(&path).unwrap();
            assert_eq!(cfg.widgets.left, ["media"]);
            assert_eq!(
                cfg.widgets.right,
                if right == ["tray"] {
                    vec!["tray", "pixpin", "ime", "clock"]
                } else {
                    right
                }
            );
            cfg.widgets.right = vec!["tray".into()];
            cfg.save_to_path(&path).unwrap();
            assert_eq!(
                DockConfig::load_from_path(&path).unwrap().widgets.right,
                ["tray"]
            );
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn schema_five_migrates_only_factory_settings() {
        let path = std::env::temp_dir().join(format!("dock-{}-v5.toml", std::process::id()));
        for (input, expected) in [(1.55, 1.18), (1.551, 1.551)] {
            fs::write(&path, format!("schema_version = 5\n[magnification]\nenabled=false\nmax_scale={input}\nsigma=88.0\nspring_stiffness=280.0\nspring_damping=26.0")).unwrap();
            let m = DockConfig::load_from_path(&path).unwrap().magnification;
            assert!(!m.enabled);
            assert_eq!(m.max_scale, expected);
            let saved = DockConfig::load_from_path(&path).unwrap();
            assert_eq!(saved.schema_version, 6);
            assert_eq!(saved.magnification.max_scale, expected);
            let params = (m.sigma, m.spring_stiffness, m.spring_damping);
            assert_eq!(
                params,
                if expected == 1.18 {
                    (68., 340., 40.)
                } else {
                    (88., 280., 26.)
                }
            );
        }
        fs::remove_file(path).unwrap();
    }
}
