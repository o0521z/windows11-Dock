//! Native GPU renderer backed by Direct3D 11 + Direct2D + DirectWrite + DirectComposition on Windows 11.
//!
//! No WebView or browser engine is used. On non-Windows hosts a `NullRenderer`
//! allows workspace compilation and core tests to succeed cleanly.

#[cfg(windows)]
pub mod dcomp;

use dock_core::{AppearanceConfig, DockItem, DockLayoutFrame, IconCache, ThemePreset};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("GPU renderer initialization failed: {0}")]
    Init(String),
    #[error("frame presentation failed: {0}")]
    Present(String),
}

/// Optional visual metadata passed into each rendered frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameExtras {
    pub hovered_item: Option<usize>,
    pub hovered_widget: Option<usize>,
    pub dragged_item: Option<usize>,
    pub show_tooltip: bool,
    pub show_wake_pill: bool,
    pub wake_pill_hovered: bool,
}

pub trait DockRenderer {
    fn resize(&mut self, width: u32, height: u32) -> Result<(), RenderError>;

    fn render_frame(
        &mut self,
        layout: &DockLayoutFrame,
        items: &[DockItem],
        icons: &IconCache,
        appearance: &AppearanceConfig,
        corner_radius: f32,
        extras: FrameExtras,
    ) -> Result<(), RenderError>;
}

/// Palette derived from the active `ThemePreset`.
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub bg_rgba: [f32; 4],
    pub border_rgba: [f32; 4],
    pub divider_rgba: [f32; 4],
    pub tile_rgba: [f32; 4],
    pub text_rgba: [f32; 4],
    pub tooltip_bg_rgba: [f32; 4],
    pub indicator_rgba: [f32; 4],
}

impl ThemeColors {
    pub fn from_appearance(appearance: &AppearanceConfig) -> Self {
        let base_a = appearance.background_opacity.clamp(0.05, 1.0);
        // When Windows 11 hardware Acrylic backdrop is active behind a unified glass pill,
        // keep the D2D tint subtle so the real frosted blur shines through cleanly.
        let bg_a = if appearance.acrylic_backdrop
            && appearance.theme.is_glass()
            && !appearance.separate_blocks
        {
            (base_a * 0.48).clamp(0.14, 0.55)
        } else {
            base_a
        };
        let border_a = appearance.border_opacity.clamp(0.0, 1.0);

        match appearance.theme {
            ThemePreset::GlassDark | ThemePreset::MonolithDark => Self {
                bg_rgba: [0.09, 0.09, 0.11, bg_a],
                border_rgba: [1.0, 1.0, 1.0, border_a],
                divider_rgba: [1.0, 1.0, 1.0, 0.18],
                tile_rgba: [0.24, 0.52, 0.96, 0.92],
                text_rgba: [0.96, 0.97, 0.99, 0.96],
                tooltip_bg_rgba: [0.08, 0.09, 0.12, 0.88],
                indicator_rgba: [0.95, 0.97, 1.0, 0.92],
            },
            ThemePreset::GlassLight | ThemePreset::MonolithLight => Self {
                bg_rgba: [0.95, 0.96, 0.98, bg_a],
                border_rgba: [0.0, 0.0, 0.0, border_a],
                divider_rgba: [0.0, 0.0, 0.0, 0.14],
                tile_rgba: [0.16, 0.45, 0.92, 0.92],
                text_rgba: [0.10, 0.11, 0.14, 0.94],
                tooltip_bg_rgba: [0.97, 0.98, 1.0, 0.92],
                indicator_rgba: [0.12, 0.14, 0.18, 0.85],
            },
        }
    }
}

/// Headless no-op renderer used on non-Windows platforms and tests.
pub struct NullRenderer;

impl DockRenderer for NullRenderer {
    fn resize(&mut self, _width: u32, _height: u32) -> Result<(), RenderError> {
        Ok(())
    }

    fn render_frame(
        &mut self,
        _layout: &DockLayoutFrame,
        _items: &[DockItem],
        _icons: &IconCache,
        _appearance: &AppearanceConfig,
        _corner_radius: f32,
        _extras: FrameExtras,
    ) -> Result<(), RenderError> {
        Ok(())
    }
}

/// Creates the platform-native GPU renderer.
pub fn create_renderer(
    raw_hwnd: usize,
    width: u32,
    height: u32,
) -> Result<Box<dyn DockRenderer>, RenderError> {
    #[cfg(windows)]
    {
        let renderer = dcomp::DCompRenderer::new(raw_hwnd, width, height)?;
        Ok(Box::new(renderer))
    }

    #[cfg(not(windows))]
    {
        let _ = (raw_hwnd, width, height);
        Ok(Box::new(NullRenderer))
    }
}
