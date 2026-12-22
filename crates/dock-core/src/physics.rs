use crate::config::{DockSettings, MagnificationConfig};
use crate::widget::{WidgetRenderModel, WidgetZone};

/// Critically/lightly damped 1D spring for smooth 120Hz/144Hz animations.
#[derive(Debug, Clone, Copy)]
pub struct Spring1D {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
}

impl Spring1D {
    pub fn new(initial: f32) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Advances the spring by `dt` seconds. Returns `true` if still animating.
    pub fn step(&mut self, dt: f32, stiffness: f32, damping: f32) -> bool {
        let clamped_dt = dt.clamp(0.0, 0.05);
        // Substep slow frames so damping cannot reverse the velocity every frame.
        let steps = (clamped_dt * 120.0).ceil().max(1.0) as usize;
        let step = clamped_dt / steps as f32;
        for _ in 0..steps {
            let force = stiffness * (self.target - self.value) - damping * self.velocity;
            self.velocity += force * step;
            self.value += self.velocity * step;
        }

        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }

    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.002 && self.velocity.abs() < 0.01
    }
}

/// Computed screen-local layout for a single icon slot in the current frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ItemLayout {
    pub index: usize,
    pub center_x: f32,
    pub bottom_y: f32,
    pub size: f32,
    pub scale: f32,
    pub bounce_offset_y: f32,
}

/// Computed screen-local layout for a left- or right-zone dock widget slot.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetLayout {
    pub zone: WidgetZone,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub model: WidgetRenderModel,
}

/// Bounding box of an individual dock zone (used for Astradock-style `separate_blocks` capsules).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlockRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// Full frame layout computed by `MagnificationEngine`, consumed directly by `dock-render`.
#[derive(Debug, Clone, PartialEq)]
pub struct DockLayoutFrame {
    pub dock_left: f32,
    pub dock_top: f32,
    pub dock_width: f32,
    pub dock_height: f32,
    pub left_divider_x: Option<f32>,
    pub right_divider_x: Option<f32>,
    pub items: Vec<ItemLayout>,
    pub widgets: Vec<WidgetLayout>,
    pub blocks: Vec<BlockRect>,
    /// Visual bounding box of the bottom-center wake indicator bar when collapsed.
    pub wake_pill: BlockRect,
    /// Forgiving click hit-test bounding box around `wake_pill`.
    pub wake_hit: BlockRect,
    pub is_animating: bool,
}

/// Stateful macOS-style magnification & 3-zone layout solver.
///
/// Key property for 0% idle CPU: `step()` returns `DockLayoutFrame.is_animating = false`
/// as soon as all springs settle, allowing the host message loop to stop requesting frames.
#[derive(Debug, Clone)]
pub struct MagnificationEngine {
    scales: Vec<Spring1D>,
    bounces: Vec<Spring1D>,
    visibility_slide: Spring1D,
}

impl MagnificationEngine {
    pub fn new(item_count: usize) -> Self {
        Self {
            scales: (0..item_count).map(|_| Spring1D::new(1.0)).collect(),
            bounces: (0..item_count).map(|_| Spring1D::new(0.0)).collect(),
            visibility_slide: Spring1D::new(0.0),
        }
    }

    pub fn sync_item_count(&mut self, item_count: usize) {
        while self.scales.len() < item_count {
            self.scales.push(Spring1D::new(1.0));
            self.bounces.push(Spring1D::new(0.0));
        }
        self.scales.truncate(item_count);
        self.bounces.truncate(item_count);
    }

    /// Triggers a launch bounce impulse on an icon (like macOS Dock).
    pub fn trigger_bounce(&mut self, index: usize) {
        if let Some(bounce) = self.bounces.get_mut(index) {
            bounce.velocity = -72.0;
        }
    }

    /// Sets vertical hide progress (`0.0` = fully visible, `1.0` = fully hidden off-edge).
    pub fn set_hidden_progress(&mut self, hidden: bool) {
        self.visibility_slide
            .set_target(if hidden { 1.0 } else { 0.0 });
    }

    /// Returns true while any app icon is magnified above resting scale or bouncing.
    pub fn has_active_icon_motion(&self) -> bool {
        self.scales
            .iter()
            .any(|s| (s.value - 1.0).abs() > 0.004 || s.velocity.abs() > 0.01)
            || self
                .bounces
                .iter()
                .any(|b| b.value.abs() > 0.3 || b.velocity.abs() > 0.01)
    }

    pub fn step(
        &mut self,
        item_count: usize,
        pointer_x: Option<f32>,
        surface_width: f32,
        surface_height: f32,
        dt: f32,
        dock_cfg: &DockSettings,
        mag_cfg: &MagnificationConfig,
    ) -> DockLayoutFrame {
        self.step_three_zone(
            &[],
            item_count,
            &[],
            pointer_x,
            surface_width,
            surface_height,
            dt,
            dock_cfg,
            mag_cfg,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn step_with_widgets(
        &mut self,
        item_count: usize,
        right_widgets: &[WidgetRenderModel],
        pointer_x: Option<f32>,
        surface_width: f32,
        surface_height: f32,
        dt: f32,
        dock_cfg: &DockSettings,
        mag_cfg: &MagnificationConfig,
    ) -> DockLayoutFrame {
        self.step_three_zone(
            &[],
            item_count,
            right_widgets,
            pointer_x,
            surface_width,
            surface_height,
            dt,
            dock_cfg,
            mag_cfg,
        )
    }

    /// Solves full Astradock-style 3-zone layout: `[Left Widgets] | [Magnified App Icons] | [Right Widgets]`.
    #[allow(clippy::too_many_arguments)]
    pub fn step_three_zone(
        &mut self,
        left_widgets: &[WidgetRenderModel],
        item_count: usize,
        right_widgets: &[WidgetRenderModel],
        pointer_x: Option<f32>,
        surface_width: f32,
        surface_height: f32,
        dt: f32,
        dock_cfg: &DockSettings,
        mag_cfg: &MagnificationConfig,
    ) -> DockLayoutFrame {
        self.sync_item_count(item_count);

        let base_size = dock_cfg.icon_size;
        let spacing = dock_cfg.icon_spacing;
        let base_stride = base_size + spacing;
        let div_gap = 16.0;

        let left_w = zone_widgets_width(left_widgets, spacing);
        let right_w = zone_widgets_width(right_widgets, spacing);
        let has_left_div = !left_widgets.is_empty() && item_count > 0;
        let has_right_div =
            !right_widgets.is_empty() && (item_count > 0 || !left_widgets.is_empty());

        let left_div_w = if has_left_div { div_gap } else { 0.0 };
        let right_div_w = if has_right_div { div_gap } else { 0.0 };

        let unscaled_icons_w = if item_count == 0 {
            0.0
        } else {
            item_count as f32 * base_size + (item_count - 1) as f32 * spacing
        };

        let unscaled_total_w = left_w + left_div_w + unscaled_icons_w + right_div_w + right_w;
        let base_icons_start_x = (surface_width - unscaled_total_w) * 0.5 + left_w + left_div_w;

        // 1. Gaussian magnification around baseline icon centers.
        let sigma = mag_cfg.sigma.max(1.0);
        let two_sigma_sq = 2.0 * sigma * sigma;
        for (i, spring) in self.scales.iter_mut().enumerate() {
            let target_scale = match (mag_cfg.enabled, pointer_x) {
                (true, Some(mx)) => {
                    let base_center = base_icons_start_x + i as f32 * base_stride + base_size * 0.5;
                    let dist = mx - base_center;
                    let factor = (-dist * dist / two_sigma_sq).exp();
                    1.0 + (mag_cfg.max_scale - 1.0).max(0.0) * factor
                }
                _ => 1.0,
            };
            spring.set_target(target_scale);
        }

        // 2. Step springs & settle check.
        let mut is_animating =
            self.visibility_slide
                .step(dt, mag_cfg.spring_stiffness, mag_cfg.spring_damping);
        for spring in &mut self.scales {
            if spring.step(dt, mag_cfg.spring_stiffness, mag_cfg.spring_damping) {
                is_animating = true;
            }
        }
        for bounce in &mut self.bounces {
            if bounce.step(dt, 320.0, 36.0) {
                is_animating = true;
            }
        }

        // 3. Lay out all 3 zones horizontally centered on the surface.
        let total_items_w: f32 = self
            .scales
            .iter()
            .map(|s| base_size * s.value.max(0.5))
            .sum::<f32>()
            + if item_count > 1 {
                (item_count - 1) as f32 * spacing
            } else {
                0.0
            };

        let dock_width =
            left_w + left_div_w + total_items_w + right_div_w + right_w + dock_cfg.padding_x * 2.0;
        let dock_height = base_size + dock_cfg.padding_y * 2.0;
        let slide_offset =
            self.visibility_slide.value * (dock_height + dock_cfg.bottom_margin + 24.0);
        let dock_left = (surface_width - dock_width) * 0.5;
        let dock_top = surface_height - dock_cfg.bottom_margin - dock_height + slide_offset;
        // Reserve 2.5px above the bottom padding so magnified icons never overlap the running dot.
        let icon_baseline_bottom = dock_top + dock_height - dock_cfg.padding_y - 2.5;

        let mut cursor_x = dock_left + dock_cfg.padding_x;
        let mut widgets = Vec::with_capacity(left_widgets.len() + right_widgets.len());
        let mut blocks = Vec::new();

        // Left widget block
        if !left_widgets.is_empty() {
            let block_left = cursor_x - 8.0;
            for (idx, model) in left_widgets.iter().enumerate() {
                widgets.push(WidgetLayout {
                    zone: WidgetZone::Left,
                    left: cursor_x,
                    top: dock_top + dock_cfg.padding_y,
                    width: model.preferred_width,
                    height: base_size,
                    model: model.clone(),
                });
                cursor_x += model.preferred_width;
                if idx + 1 < left_widgets.len() {
                    cursor_x += spacing;
                }
            }
            let block_right = cursor_x + 8.0;
            blocks.push(BlockRect {
                left: block_left,
                top: dock_top,
                width: block_right - block_left,
                height: dock_height,
            });
        }

        let left_divider_x = if has_left_div {
            let x = cursor_x + div_gap * 0.5;
            cursor_x += div_gap;
            Some(x)
        } else {
            None
        };

        // Center app icon block
        let mut items = Vec::with_capacity(item_count);
        if item_count > 0 {
            let block_left = cursor_x - 8.0;
            for i in 0..item_count {
                let scale = self.scales[i].value.max(0.5);
                let size = base_size * scale;
                let center_x = cursor_x + size * 0.5;
                let bounce_offset_y = self.bounces[i].value.min(0.0);

                items.push(ItemLayout {
                    index: i,
                    center_x,
                    bottom_y: icon_baseline_bottom + bounce_offset_y,
                    size,
                    scale,
                    bounce_offset_y,
                });

                cursor_x += size;
                if i + 1 < item_count {
                    cursor_x += spacing;
                }
            }
            let block_right = cursor_x + 8.0;
            blocks.push(BlockRect {
                left: block_left,
                top: dock_top,
                width: block_right - block_left,
                height: dock_height,
            });
        }

        let right_divider_x = if has_right_div {
            let x = cursor_x + div_gap * 0.5;
            cursor_x += div_gap;
            Some(x)
        } else {
            None
        };

        // Right widget block
        if !right_widgets.is_empty() {
            let block_left = cursor_x - 8.0;
            for (idx, model) in right_widgets.iter().enumerate() {
                widgets.push(WidgetLayout {
                    zone: WidgetZone::Right,
                    left: cursor_x,
                    top: dock_top + dock_cfg.padding_y,
                    width: model.preferred_width,
                    height: base_size,
                    model: model.clone(),
                });
                cursor_x += model.preferred_width;
                if idx + 1 < right_widgets.len() {
                    cursor_x += spacing;
                }
            }
            let block_right = cursor_x + 8.0;
            blocks.push(BlockRect {
                left: block_left,
                top: dock_top,
                width: block_right - block_left,
                height: dock_height,
            });
        }

        let wake_w = 128.0_f32.min((surface_width - 32.0).max(60.0));
        let wake_h = 5.0_f32;
        let wake_pill = BlockRect {
            left: (surface_width - wake_w) * 0.5,
            top: (surface_height - 10.0).max(0.0),
            width: wake_w,
            height: wake_h,
        };
        let wake_hit_w = wake_w + 36.0;
        let wake_hit = BlockRect {
            left: (surface_width - wake_hit_w) * 0.5,
            top: (surface_height - 22.0).max(0.0),
            width: wake_hit_w,
            height: 22.0,
        };

        DockLayoutFrame {
            dock_left,
            dock_top,
            dock_width,
            dock_height,
            left_divider_x,
            right_divider_x,
            items,
            widgets,
            blocks,
            wake_pill,
            wake_hit,
            is_animating,
        }
    }

    /// Returns `true` if `(x, y)` lies within the bottom-center wake indicator click zone.
    pub fn hit_test_wake_pill(frame: &DockLayoutFrame, x: f32, y: f32) -> bool {
        let b = frame.wake_hit;
        x >= b.left && x <= b.left + b.width && y >= b.top && y <= b.top + b.height
    }

    pub fn hit_test(frame: &DockLayoutFrame, x: f32, y: f32) -> Option<usize> {
        for item in &frame.items {
            let half = item.size * 0.5;
            let left = item.center_x - half;
            let right = item.center_x + half;
            let top = item.bottom_y - item.size;
            let bottom = item.bottom_y;
            if x >= left && x <= right && y >= top && y <= bottom {
                return Some(item.index);
            }
        }
        None
    }

    pub fn hit_test_widget(frame: &DockLayoutFrame, x: f32, y: f32) -> Option<&WidgetLayout> {
        frame
            .widgets
            .iter()
            .find(|w| x >= w.left && x <= w.left + w.width && y >= w.top && y <= w.top + w.height)
    }

    pub fn nearest_slot_index(
        frame: &DockLayoutFrame,
        x: f32,
        max_index_exclusive: usize,
    ) -> Option<usize> {
        Self::nearest_slot_in_range(frame, x, 0, max_index_exclusive)
    }

    pub fn nearest_slot_in_range(
        frame: &DockLayoutFrame,
        x: f32,
        start_index: usize,
        end_index_exclusive: usize,
    ) -> Option<usize> {
        let end = end_index_exclusive.min(frame.items.len());
        if !x.is_finite() || start_index >= end {
            return None;
        }
        let mut best_idx = start_index;
        let mut best_dist = f32::MAX;
        for item in &frame.items[start_index..end] {
            let d = (item.center_x - x).abs();
            if d < best_dist {
                best_dist = d;
                best_idx = item.index;
            }
        }
        Some(best_idx)
    }
}

fn zone_widgets_width(widgets: &[WidgetRenderModel], spacing: f32) -> f32 {
    if widgets.is_empty() {
        0.0
    } else {
        widgets.iter().map(|w| w.preferred_width).sum::<f32>()
            + (widgets.len() - 1) as f32 * spacing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnification_peaks_at_hovered_icon_and_settles_to_zero_cpu() {
        let dock_cfg = DockSettings::default();
        let mag_cfg = MagnificationConfig::default();
        let mut engine = MagnificationEngine::new(5);

        let mut frame = engine.step(5, Some(960.0), 1920.0, 140.0, 0.016, &dock_cfg, &mag_cfg);
        for _ in 0..120 {
            frame = engine.step(5, Some(960.0), 1920.0, 140.0, 0.016, &dock_cfg, &mag_cfg);
        }

        assert!(
            !frame.is_animating,
            "springs should settle to allow 0% idle CPU"
        );
        assert!(frame.items[2].scale > frame.items[1].scale);
        assert!(frame.items[1].scale > frame.items[0].scale);
        assert!((frame.items[2].scale - mag_cfg.max_scale).abs() < 0.05);

        for _ in 0..120 {
            frame = engine.step(5, None, 1920.0, 140.0, 0.016, &dock_cfg, &mag_cfg);
        }
        assert!(!frame.is_animating);
        for item in &frame.items {
            assert!((item.scale - 1.0).abs() < 0.01);
        }
    }

    #[test]
    fn wake_hit_is_centered_at_bottom_even_when_dock_slides_away() {
        let mut engine = MagnificationEngine::new(0);
        engine.set_hidden_progress(true);
        let frame = engine.step(
            0,
            None,
            1920.0,
            164.0,
            0.016,
            &DockSettings::default(),
            &MagnificationConfig::default(),
        );
        assert!(MagnificationEngine::hit_test_wake_pill(
            &frame, 960.0, 163.0
        ));
        assert!(!MagnificationEngine::hit_test_wake_pill(
            &frame, 960.0, 141.0
        ));
        assert!(!MagnificationEngine::hit_test_wake_pill(
            &frame, 877.0, 163.0
        ));
    }

    #[test]
    fn hit_test_finds_expected_item() {
        let dock_cfg = DockSettings::default();
        let mag_cfg = MagnificationConfig::default();
        let mut engine = MagnificationEngine::new(3);
        let frame = engine.step(3, None, 1000.0, 120.0, 0.016, &dock_cfg, &mag_cfg);
        let mid = frame.items[1];
        assert_eq!(
            MagnificationEngine::hit_test(&frame, mid.center_x, mid.bottom_y - mid.size * 0.5),
            Some(1)
        );
        assert_eq!(MagnificationEngine::hit_test(&frame, 5.0, 5.0), None);
    }

    #[test]
    fn three_zone_layout_places_left_center_right_blocks_and_hit_tests_widgets() {
        let dock_cfg = DockSettings::default();
        let mag_cfg = MagnificationConfig::default();
        let mut engine = MagnificationEngine::new(2);
        let left = vec![WidgetRenderModel {
            widget_id: "sysmon".into(),
            primary_text: "CPU 12%".into(),
            secondary_text: Some("RAM 48%".into()),
            preferred_width: 78.0,
            badge_count: None,
        }];
        let right = vec![WidgetRenderModel {
            widget_id: "clock".into(),
            primary_text: "16:30".into(),
            secondary_text: Some("Mon 21".into()),
            preferred_width: 58.0,
            badge_count: None,
        }];
        let frame = engine.step_three_zone(
            &left, 2, &right, None, 1400.0, 160.0, 0.016, &dock_cfg, &mag_cfg,
        );
        assert!(frame.left_divider_x.is_some());
        assert!(frame.right_divider_x.is_some());
        assert_eq!(frame.blocks.len(), 3);
        assert_eq!(frame.widgets.len(), 2);

        let w = &frame.widgets[1];
        let hit = MagnificationEngine::hit_test_widget(&frame, w.left + 10.0, w.top + 10.0)
            .expect("should hit clock widget");
        assert_eq!(hit.model.widget_id, "clock");

        // Verify left and right padding symmetry (zero divider spacing drift).
        let left_pad = frame.widgets[0].left - frame.dock_left;
        let right_edge = frame.widgets[1].left + frame.widgets[1].width;
        let right_pad = (frame.dock_left + frame.dock_width) - right_edge;
        assert!((left_pad - dock_cfg.padding_x).abs() < 0.01);
        assert!((right_pad - dock_cfg.padding_x).abs() < 0.01);
    }
}

#[test]
fn drag_slots_are_bounded_even_with_an_old_frame() {
    let frame = MagnificationEngine::new(4).step(
        4,
        None,
        800.0,
        164.0,
        0.01,
        &DockSettings::default(),
        &MagnificationConfig::default(),
    );
    let nearest = |x, a, b| MagnificationEngine::nearest_slot_in_range(&frame, x, a, b);
    assert_eq!(nearest(-100.0, 2, 8), Some(2));
    assert_eq!(nearest(900.0, 0, 2), Some(1));
    assert_eq!(nearest(1.0, 4, 8), None);
    assert_eq!(nearest(f32::NAN, 0, 1), None);
}

#[test]
fn magnetic_motion_settles_without_overshoot_on_slow_frames() {
    let mut spring = Spring1D::new(1.0);
    spring.set_target(1.18);
    for _ in 0..60 {
        let before = spring.value;
        spring.step(0.05, 340., 40.);
        assert!((before..=1.18).contains(&spring.value));
    }
    assert!(spring.is_settled());
    let mut engine = MagnificationEngine::new(1);
    engine.trigger_bounce(0);
    for _ in 0..60 {
        engine.step(
            1,
            None,
            180.,
            66.,
            0.05,
            &DockSettings::default(),
            &MagnificationConfig::default(),
        );
        assert!((-2.0..=0.0).contains(&engine.bounces[0].value));
    }
    assert!(!engine.has_active_icon_motion());
}
