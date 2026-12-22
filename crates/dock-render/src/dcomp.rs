//! Direct3D 11 + Direct2D + DirectWrite + DirectComposition native renderer for Windows 11.

use crate::{DockRenderer, FrameExtras, RenderError, ThemeColors};
use dock_core::{AppearanceConfig, DockItem, DockLayoutFrame, IconBitmap, IconCache};
use std::collections::HashMap;
use std::ffi::c_void;
use windows::core::{w, Interface};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

pub struct DCompRenderer {
    _d3d_device: ID3D11Device,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    _dwrite_factory: IDWriteFactory,
    widget_primary_fmt: IDWriteTextFormat,
    widget_secondary_fmt: IDWriteTextFormat,
    tooltip_text_format: IDWriteTextFormat,
    swap_chain: IDXGISwapChain1,
    target_bitmap: Option<ID2D1Bitmap1>,
    pending_resize: Option<(u32, u32)>,
    dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    gpu_icons: HashMap<String, ID2D1Bitmap1>,
}

impl DCompRenderer {
    pub fn new(raw_hwnd: usize, width: u32, height: u32) -> Result<Self, RenderError> {
        unsafe {
            let mut d3d_device: Option<ID3D11Device> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d_device),
                None,
                None,
            )
            .map_err(|e| RenderError::Init(format!("D3D11CreateDevice: {e}")))?;
            let d3d_device =
                d3d_device.ok_or_else(|| RenderError::Init("null D3D11 device".into()))?;
            let dxgi_device: IDXGIDevice = d3d_device
                .cast()
                .map_err(|e| RenderError::Init(format!("cast IDXGIDevice: {e}")))?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| RenderError::Init(format!("D2D1CreateFactory: {e}")))?;
            let d2d_device = d2d_factory
                .CreateDevice(&dxgi_device)
                .map_err(|e| RenderError::Init(format!("ID2D1Factory1::CreateDevice: {e}")))?;
            let d2d_context = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .map_err(|e| RenderError::Init(format!("CreateDeviceContext: {e}")))?;

            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| RenderError::Init(format!("DWriteCreateFactory: {e}")))?;

            let widget_primary_fmt = dwrite_factory
                .CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    12.5,
                    w!("zh-CN"),
                )
                .map_err(|e| RenderError::Init(format!("CreateTextFormat primary: {e}")))?;
            let _ = widget_primary_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = widget_primary_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            let widget_secondary_fmt = dwrite_factory
                .CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    10.0,
                    w!("zh-CN"),
                )
                .map_err(|e| RenderError::Init(format!("CreateTextFormat secondary: {e}")))?;
            let _ = widget_secondary_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = widget_secondary_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            let tooltip_text_format = dwrite_factory
                .CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    12.0,
                    w!("zh-CN"),
                )
                .map_err(|e| RenderError::Init(format!("CreateTextFormat tooltip: {e}")))?;
            let _ = tooltip_text_format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = tooltip_text_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))
                .map_err(|e| RenderError::Init(format!("CreateDXGIFactory2: {e}")))?;

            let swap_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width.max(1),
                Height: height.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };

            let swap_chain = dxgi_factory
                .CreateSwapChainForComposition(&dxgi_device, &swap_desc, None)
                .map_err(|e| RenderError::Init(format!("CreateSwapChainForComposition: {e}")))?;

            let back_buffer: IDXGISurface = swap_chain
                .GetBuffer(0)
                .map_err(|e| RenderError::Init(format!("GetBuffer(0): {e}")))?;

            let bitmap_props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };

            let target_bitmap = d2d_context
                .CreateBitmapFromDxgiSurface(&back_buffer, Some(&bitmap_props))
                .map_err(|e| RenderError::Init(format!("CreateBitmapFromDxgiSurface: {e}")))?;
            d2d_context.SetTarget(&target_bitmap);

            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)
                .map_err(|e| RenderError::Init(format!("DCompositionCreateDevice: {e}")))?;
            let hwnd = HWND(raw_hwnd as *mut c_void);
            let dcomp_target = dcomp_device
                .CreateTargetForHwnd(hwnd, true)
                .map_err(|e| RenderError::Init(format!("CreateTargetForHwnd: {e}")))?;
            let dcomp_visual = dcomp_device
                .CreateVisual()
                .map_err(|e| RenderError::Init(format!("CreateVisual: {e}")))?;
            dcomp_visual
                .SetContent(&swap_chain)
                .map_err(|e| RenderError::Init(format!("SetContent: {e}")))?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| RenderError::Init(format!("SetRoot: {e}")))?;
            dcomp_device
                .Commit()
                .map_err(|e| RenderError::Init(format!("Commit: {e}")))?;

            Ok(Self {
                _d3d_device: d3d_device,
                _d2d_factory: d2d_factory,
                _d2d_device: d2d_device,
                d2d_context,
                _dwrite_factory: dwrite_factory,
                widget_primary_fmt,
                widget_secondary_fmt,
                tooltip_text_format,
                swap_chain,
                target_bitmap: Some(target_bitmap),
                pending_resize: None,
                dcomp_device,
                _dcomp_target: dcomp_target,
                _dcomp_visual: dcomp_visual,
                gpu_icons: HashMap::new(),
            })
        }
    }

    fn upload_icon_if_needed(&mut self, key: &str, bitmap: &IconBitmap) {
        if self.gpu_icons.contains_key(key) {
            return;
        }
        let Some(pitch) = bitmap.width.checked_mul(4) else {
            return;
        };
        if pitch == 0 || bitmap.height == 0
            || (pitch as usize).checked_mul(bitmap.height as usize) != Some(bitmap.premultiplied_bgra.len())
        {
            return;
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            ..Default::default()
        };
        unsafe {
            if let Ok(gpu_bmp) = self.d2d_context.CreateBitmap(
                D2D_SIZE_U {
                    width: bitmap.width,
                    height: bitmap.height,
                },
                Some(bitmap.premultiplied_bgra.as_ptr() as *const c_void),
                pitch,
                &props,
            ) {
                self.gpu_icons.insert(key.to_string(), gpu_bmp);
            }
        }
    }
}

impl DockRenderer for DCompRenderer {
    fn resize(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        let w = width.max(1);
        let h = height.max(1);
        self.pending_resize = Some((w, h));
        unsafe {
            self.d2d_context.SetTarget(None);
            self.target_bitmap = None;

            self.swap_chain
                .ResizeBuffers(
                    2,
                    w,
                    h,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
                .map_err(|e| RenderError::Present(format!("ResizeBuffers: {e}")))?;

            let back_buffer: IDXGISurface = self
                .swap_chain
                .GetBuffer(0)
                .map_err(|e| RenderError::Present(format!("GetBuffer(0) after resize: {e}")))?;

            let bitmap_props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };

            let target_bitmap = self
                .d2d_context
                .CreateBitmapFromDxgiSurface(&back_buffer, Some(&bitmap_props))
                .map_err(|e| RenderError::Present(format!("recreate target bitmap: {e}")))?;
            self.d2d_context.SetTarget(&target_bitmap);
            self.target_bitmap = Some(target_bitmap);
            self.dcomp_device.Commit()
                .map_err(|e| RenderError::Present(format!("Commit after resize: {e}")))?;
            self.pending_resize = None;
        }
        Ok(())
    }

    fn render_frame(
        &mut self,
        layout: &DockLayoutFrame,
        items: &[DockItem],
        icons: &IconCache,
        appearance: &AppearanceConfig,
        corner_radius: f32,
        extras: FrameExtras,
    ) -> Result<(), RenderError> {
        if let Some((w, h)) = self.pending_resize {
            self.resize(w, h)?;
        }
        if self.target_bitmap.is_none() {
            return Err(RenderError::Present("missing swapchain target".into()));
        }
        for item in items {
            if let Some(bmp) = icons.get(&item.executable) {
                self.upload_icon_if_needed(&item.executable, bmp);
            }
        }

        let colors = ThemeColors::from_appearance(appearance);
        let muted_text = [
            colors.text_rgba[0],
            colors.text_rgba[1],
            colors.text_rgba[2],
            colors.text_rgba[3] * 0.68,
        ];

        unsafe {
            let ctx = &self.d2d_context;
            let bg_brush = ctx
                .CreateSolidColorBrush(&rgba(colors.bg_rgba), None)
                .map_err(|e| RenderError::Present(format!("bg brush: {e}")))?;
            let border_brush = ctx
                .CreateSolidColorBrush(&rgba(colors.border_rgba), None)
                .map_err(|e| RenderError::Present(format!("border brush: {e}")))?;
            let divider_brush = ctx
                .CreateSolidColorBrush(&rgba(colors.divider_rgba), None)
                .map_err(|e| RenderError::Present(format!("divider brush: {e}")))?;
            let tile_brush = ctx
                .CreateSolidColorBrush(&rgba(colors.tile_rgba), None)
                .map_err(|e| RenderError::Present(format!("tile brush: {e}")))?;
            let text_brush = ctx
                .CreateSolidColorBrush(&rgba(colors.text_rgba), None)
                .map_err(|e| RenderError::Present(format!("text brush: {e}")))?;
            let muted_brush = ctx
                .CreateSolidColorBrush(&rgba(muted_text), None)
                .map_err(|e| RenderError::Present(format!("muted brush: {e}")))?;
            let tooltip_bg_brush = ctx
                .CreateSolidColorBrush(&rgba(colors.tooltip_bg_rgba), None)
                .map_err(|e| RenderError::Present(format!("tooltip brush: {e}")))?;
            let dot_brush = ctx
                .CreateSolidColorBrush(&rgba(colors.indicator_rgba), None)
                .map_err(|e| RenderError::Present(format!("dot brush: {e}")))?;

            let widget_hover_rgba = if appearance.theme.is_dark() {
                [1.0, 1.0, 1.0, 0.14]
            } else {
                [0.0, 0.0, 0.0, 0.09]
            };
            let widget_hover_brush = ctx
                .CreateSolidColorBrush(&rgba(widget_hover_rgba), None)
                .map_err(|e| RenderError::Present(format!("widget hover brush: {e}")))?;
            let search_pill_rgba = if appearance.theme.is_dark() {
                [1.0, 1.0, 1.0, 0.10]
            } else {
                [0.0, 0.0, 0.0, 0.06]
            };
            let search_pill_brush = ctx
                .CreateSolidColorBrush(&rgba(search_pill_rgba), None)
                .map_err(|e| RenderError::Present(format!("search pill brush: {e}")))?;
            // Windows 11 4-pane blue Start logo brushes
            let win_tl_brush = ctx
                .CreateSolidColorBrush(&rgba([0.30, 0.76, 1.00, 1.0]), None)
                .map_err(|e| RenderError::Present(format!("win tl brush: {e}")))?;
            let win_tr_brush = ctx
                .CreateSolidColorBrush(&rgba([0.17, 0.66, 0.97, 1.0]), None)
                .map_err(|e| RenderError::Present(format!("win tr brush: {e}")))?;
            let win_bl_brush = ctx
                .CreateSolidColorBrush(&rgba([0.11, 0.56, 0.92, 1.0]), None)
                .map_err(|e| RenderError::Present(format!("win bl brush: {e}")))?;
            let win_br_brush = ctx
                .CreateSolidColorBrush(&rgba([0.00, 0.47, 0.83, 1.0]), None)
                .map_err(|e| RenderError::Present(format!("win br brush: {e}")))?;

            let shadow_brush = ctx
                .CreateSolidColorBrush(&rgba([0.0, 0.0, 0.0, 0.28]), None)
                .map_err(|e| RenderError::Present(format!("shadow brush: {e}")))?;
            let badge_bg_brush = ctx
                .CreateSolidColorBrush(&rgba([1.0, 0.23, 0.19, 0.96]), None)
                .map_err(|e| RenderError::Present(format!("badge bg brush: {e}")))?;
            let badge_text_brush = ctx
                .CreateSolidColorBrush(&rgba([1.0, 1.0, 1.0, 0.98]), None)
                .map_err(|e| RenderError::Present(format!("badge text brush: {e}")))?;

            // Complete fallible resource creation before starting a draw pair.
            let begin_frame = || {
                ctx.BeginDraw();
                ctx.Clear(Some(&rgba([0.0; 4])));
            };

            // 0. When a maximized/fullscreen app is active, collapse the dock into a sleek
            //    bottom-center wake indicator bar (clickable to reveal the dock).
            if extras.show_wake_pill {
                let wp = layout.wake_pill;
                let expand_x = if extras.wake_pill_hovered { 10.0 } else { 0.0 };
                let expand_y = if extras.wake_pill_hovered { 1.0 } else { 0.0 };

                let halo_brush = ctx
                    .CreateSolidColorBrush(
                        &rgba([0.05, 0.06, 0.08, if extras.wake_pill_hovered { 0.62 } else { 0.42 }]),
                        None,
                    )
                    .map_err(|e| RenderError::Present(format!("wake halo brush: {e}")))?;
                let bar_brush = ctx
                    .CreateSolidColorBrush(
                        &rgba([0.96, 0.97, 1.0, if extras.wake_pill_hovered { 0.96 } else { 0.78 }]),
                        None,
                    )
                    .map_err(|e| RenderError::Present(format!("wake bar brush: {e}")))?;

                begin_frame();
                let halo_rect = D2D_RECT_F {
                    left: wp.left - expand_x - 2.0,
                    top: wp.top - expand_y - 1.5,
                    right: wp.left + wp.width + expand_x + 2.0,
                    bottom: wp.top + wp.height + expand_y + 1.5,
                };
                let halo_r = (halo_rect.bottom - halo_rect.top) * 0.5;
                let halo_pill = D2D1_ROUNDED_RECT {
                    rect: halo_rect,
                    radiusX: halo_r,
                    radiusY: halo_r,
                };
                ctx.FillRoundedRectangle(&halo_pill, &halo_brush);
                ctx.DrawRoundedRectangle(&halo_pill, &border_brush, 0.7, None);

                let bar_rect = D2D_RECT_F {
                    left: wp.left - expand_x,
                    top: wp.top - expand_y,
                    right: wp.left + wp.width + expand_x,
                    bottom: wp.top + wp.height + expand_y,
                };
                let bar_r = (bar_rect.bottom - bar_rect.top) * 0.5;
                let bar_pill = D2D1_ROUNDED_RECT {
                    rect: bar_rect,
                    radiusX: bar_r,
                    radiusY: bar_r,
                };
                ctx.FillRoundedRectangle(&bar_pill, &bar_brush);

                if extras.wake_pill_hovered {
                    let tip_label = "点击唤出 Dock";
                    let label_w = 112.0;
                    let label_h = 24.0;
                    let anchor_cx = wp.left + wp.width * 0.5;
                    let tip_rect = D2D_RECT_F {
                        left: anchor_cx - label_w * 0.5,
                        top: (bar_rect.top - label_h - 8.0).max(4.0),
                        right: anchor_cx + label_w * 0.5,
                        bottom: (bar_rect.top - 8.0).max(4.0 + label_h),
                    };
                    let tip_pill = D2D1_ROUNDED_RECT {
                        rect: tip_rect,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    ctx.FillRoundedRectangle(&tip_pill, &tooltip_bg_brush);
                    ctx.DrawRoundedRectangle(&tip_pill, &border_brush, 0.8, None);
                    let utf16: Vec<u16> = tip_label.encode_utf16().collect();
                    ctx.DrawText(
                        &utf16,
                        &self.tooltip_text_format,
                        &tip_rect,
                        &text_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                ctx.EndDraw(None, None)
                    .map_err(|e| RenderError::Present(format!("EndDraw wake pill: {e}")))?;
                self.swap_chain
                    .Present(1, DXGI_PRESENT(0))
                    .ok()
                    .map_err(|e| RenderError::Present(format!("Present wake pill: {e}")))?;
                return Ok(());
            }

            begin_frame();
            // 1. Draw glass background: either unified pill OR Astradock-style separate zone capsules.
            if appearance.separate_blocks && !layout.blocks.is_empty() {
                let r = corner_radius.min(16.0);
                for blk in &layout.blocks {
                    let pill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: blk.left,
                            top: blk.top,
                            right: blk.left + blk.width,
                            bottom: blk.top + blk.height,
                        },
                        radiusX: r,
                        radiusY: r,
                    };
                    ctx.FillRoundedRectangle(&pill, &bg_brush);
                    ctx.DrawRoundedRectangle(&pill, &border_brush, 1.0, None);
                }
            } else {
                let pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: layout.dock_left,
                        top: layout.dock_top,
                        right: layout.dock_left + layout.dock_width,
                        bottom: layout.dock_top + layout.dock_height,
                    },
                    radiusX: corner_radius,
                    radiusY: corner_radius,
                };
                ctx.FillRoundedRectangle(&pill, &bg_brush);
                ctx.DrawRoundedRectangle(&pill, &border_brush, 1.0, None);

                for div_x in [layout.left_divider_x, layout.right_divider_x]
                    .into_iter()
                    .flatten()
                {
                    let div_rect = D2D_RECT_F {
                        left: div_x - 0.5,
                        top: layout.dock_top + 12.0,
                        right: div_x + 0.5,
                        bottom: layout.dock_top + layout.dock_height - 12.0,
                    };
                    ctx.FillRectangle(&div_rect, &divider_brush);
                }
            }

            // 2. Draw app icons with subtle ground shadow, pinned/running divider,
            //    active foreground pill indicator, and macOS-style unread badge.
            // Draw subtle separator between pinned shortcuts and dynamic running apps (macOS / MyDockFinder style).
            let pinned_count = items.iter().take_while(|i| i.pinned).count();
            if pinned_count > 0 && pinned_count < layout.items.len() {
                if let (Some(prev), Some(next)) =
                    (layout.items.get(pinned_count - 1), layout.items.get(pinned_count))
                {
                    let sep_x = (prev.center_x + prev.size * 0.5 + next.center_x - next.size * 0.5) * 0.5;
                    let sep_rect = D2D_RECT_F {
                        left: sep_x - 0.5,
                        top: layout.dock_top + 14.0,
                        right: sep_x + 0.5,
                        bottom: layout.dock_top + layout.dock_height - 14.0,
                    };
                    ctx.FillRectangle(&sep_rect, &divider_brush);
                }
            }

            for slot in &layout.items {
                let half = slot.size * 0.5;
                let lift = if extras.dragged_item == Some(slot.index) {
                    6.0
                } else {
                    0.0
                };
                let dest = D2D_RECT_F {
                    left: slot.center_x - half,
                    top: slot.bottom_y - slot.size - lift,
                    right: slot.center_x + half,
                    bottom: slot.bottom_y - lift,
                };

                // Soft elliptical drop shadow beneath each icon for floating glass depth.
                let shadow = D2D1_ELLIPSE {
                    point: windows_numerics::Vector2::new(slot.center_x, dest.bottom - 1.0),
                    radiusX: half * 0.68,
                    radiusY: 3.2,
                };
                ctx.FillEllipse(&shadow, &shadow_brush);

                let drawn_bitmap = items
                    .get(slot.index)
                    .and_then(|item| self.gpu_icons.get(&item.executable))
                    .map(|gpu_bmp| {
                        ctx.DrawBitmap(
                            gpu_bmp,
                            Some(&dest),
                            if extras.dragged_item == Some(slot.index) {
                                0.85
                            } else {
                                1.0
                            },
                            D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                            None,
                            None,
                        );
                    })
                    .is_some();

                if !drawn_bitmap {
                    let tile = D2D1_ROUNDED_RECT {
                        rect: dest,
                        radiusX: slot.size * 0.22,
                        radiusY: slot.size * 0.22,
                    };
                    ctx.FillRoundedRectangle(&tile, &tile_brush);
                    if let Some(item) = items.get(slot.index) {
                        if let Some(ch) = item.name.chars().next() {
                            let mono: Vec<u16> =
                                ch.to_uppercase().to_string().encode_utf16().collect();
                            ctx.DrawText(
                                &mono,
                                &self.widget_primary_fmt,
                                &dest,
                                &text_brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                }

                // Unread message badge pill (top-right corner, macOS red).
                if let Some(count) = items.get(slot.index).and_then(|i| i.unread_badge) {
                    if count > 0 {
                        let badge_label = if count > 99 {
                            "99+".to_string()
                        } else {
                            count.to_string()
                        };
                        let badge_h = 15.0;
                        let badge_w = if badge_label.len() == 1 {
                            15.0
                        } else if badge_label.len() == 2 {
                            20.0
                        } else {
                            25.0
                        };
                        let badge_rect = D2D_RECT_F {
                            left: dest.right - badge_w * 0.72,
                            top: (dest.top - 3.0).max(2.0),
                            right: dest.right + badge_w * 0.28,
                            bottom: (dest.top - 3.0).max(2.0) + badge_h,
                        };
                        let badge_pill = D2D1_ROUNDED_RECT {
                            rect: badge_rect,
                            radiusX: badge_h * 0.5,
                            radiusY: badge_h * 0.5,
                        };
                        ctx.FillRoundedRectangle(&badge_pill, &badge_bg_brush);
                        let utf16: Vec<u16> = badge_label.encode_utf16().collect();
                        ctx.DrawText(
                            &utf16,
                            &self.widget_secondary_fmt,
                            &badge_rect,
                            &badge_text_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }

                if appearance.show_running_indicator {
                    if let Some(item) = items.get(slot.index) {
                        if item.is_active() {
                            // Active foreground app gets a crisp illuminated pill indicator (Windows 11 / MyDockFinder).
                            let ind_y = layout.dock_top + layout.dock_height - 3.5;
                            let active_pill = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: slot.center_x - 6.0,
                                    top: ind_y - 1.6,
                                    right: slot.center_x + 6.0,
                                    bottom: ind_y + 1.6,
                                },
                                radiusX: 1.6,
                                radiusY: 1.6,
                            };
                            ctx.FillRoundedRectangle(&active_pill, &dot_brush);
                        } else if item.is_running() {
                            let dot = D2D1_ELLIPSE {
                                point: windows_numerics::Vector2::new(
                                    slot.center_x,
                                    layout.dock_top + layout.dock_height - 3.5,
                                ),
                                radiusX: 2.2,
                                radiusY: 2.2,
                            };
                            ctx.FillEllipse(&dot, &dot_brush);
                        }
                    }
                }
            }

            // 3. Draw Left & Right zone widgets (native Windows 11 Start logo, Search pill, Tray chevron, etc.).
            for (w_idx, w) in layout.widgets.iter().enumerate() {
                let is_hovered = extras.hovered_widget == Some(w_idx);
                if is_hovered && w.model.widget_id != "search" {
                    let hover_pill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: w.left - 3.0,
                            top: w.top + 2.0,
                            right: w.left + w.width + 3.0,
                            bottom: w.top + w.height - 2.0,
                        },
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    ctx.FillRoundedRectangle(&hover_pill, &widget_hover_brush);
                    ctx.DrawRoundedRectangle(&hover_pill, &border_brush, 0.8, None);
                }
                if w.model.widget_id == "start" {
                    // Draw crisp Windows 11 4-pane blue Start logo centered in the slot.
                    let cx = w.left + w.width * 0.5;
                    let cy = w.top + w.height * 0.5;
                    let pane = 10.5;
                    let gap = 2.0;
                    let half_gap = gap * 0.5;
                    let r = 1.6;
                    let panes = [
                        (cx - half_gap - pane, cy - half_gap - pane, &win_tl_brush),
                        (cx + half_gap, cy - half_gap - pane, &win_tr_brush),
                        (cx - half_gap - pane, cy + half_gap, &win_bl_brush),
                        (cx + half_gap, cy + half_gap, &win_br_brush),
                    ];
                    for (px, py, brush) in panes {
                        let rect = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: px,
                                top: py,
                                right: px + pane,
                                bottom: py + pane,
                            },
                            radiusX: r,
                            radiusY: r,
                        };
                        ctx.FillRoundedRectangle(&rect, brush);
                    }
                    continue;
                }

                if w.model.widget_id == "search" {
                    // Draw Windows 11 rounded Search capsule (`🔍 搜索`).
                    let pill_h = 30.0_f32.min(w.height - 8.0);
                    let pill_top = w.top + (w.height - pill_h) * 0.5;
                    let pill_rect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: w.left + 2.0,
                            top: pill_top,
                            right: w.left + w.width - 2.0,
                            bottom: pill_top + pill_h,
                        },
                        radiusX: pill_h * 0.5,
                        radiusY: pill_h * 0.5,
                    };
                    ctx.FillRoundedRectangle(
                        &pill_rect,
                        if is_hovered {
                            &widget_hover_brush
                        } else {
                            &search_pill_brush
                        },
                    );
                    ctx.DrawRoundedRectangle(&pill_rect, &border_brush, 0.9, None);

                    // Vector magnifying glass icon
                    let gx = w.left + 20.0;
                    let gy = pill_top + pill_h * 0.5 - 1.0;
                    let lens = D2D1_ELLIPSE {
                        point: windows_numerics::Vector2::new(gx, gy),
                        radiusX: 5.2,
                        radiusY: 5.2,
                    };
                    ctx.DrawEllipse(&lens, &text_brush, 1.6, None);
                    ctx.DrawLine(
                        windows_numerics::Vector2::new(gx + 3.8, gy + 3.8),
                        windows_numerics::Vector2::new(gx + 7.8, gy + 7.8),
                        &text_brush,
                        1.7,
                        None,
                    );

                    let text_rect = D2D_RECT_F {
                        left: w.left + 30.0,
                        top: pill_top,
                        right: w.left + w.width - 8.0,
                        bottom: pill_top + pill_h,
                    };
                    let utf16: Vec<u16> = w.model.primary_text.encode_utf16().collect();
                    if !utf16.is_empty() && text_rect.right > text_rect.left && text_rect.bottom > text_rect.top {
                        ctx.DrawText(
                            &utf16,
                            &self.widget_primary_fmt,
                            &text_rect,
                            &text_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    continue;
                }

                if w.model.widget_id == "pixpin" {
                    // Draw crisp PixPin viewfinder bracket + "P" icon matching Windows 11 tray style.
                    let cx = w.left + w.width * 0.5;
                    let cy = w.top + w.height * 0.5;
                    let half = 8.5;
                    let arm = 4.2;
                    let stroke = 1.5;
                    let corners = [
                        // Top-left
                        ((cx - half, cy - half), (cx - half + arm, cy - half)),
                        ((cx - half, cy - half), (cx - half, cy - half + arm)),
                        // Top-right
                        ((cx + half, cy - half), (cx + half - arm, cy - half)),
                        ((cx + half, cy - half), (cx + half, cy - half + arm)),
                        // Bottom-left
                        ((cx - half, cy + half), (cx - half + arm, cy + half)),
                        ((cx - half, cy + half), (cx - half, cy + half - arm)),
                        // Bottom-right
                        ((cx + half, cy + half), (cx + half - arm, cy + half)),
                        ((cx + half, cy + half), (cx + half, cy + half - arm)),
                    ];
                    for ((x1, y1), (x2, y2)) in corners {
                        ctx.DrawLine(
                            windows_numerics::Vector2::new(x1, y1),
                            windows_numerics::Vector2::new(x2, y2),
                            &text_brush,
                            stroke,
                            None,
                        );
                    }
                    let p_rect = D2D_RECT_F {
                        left: cx - half,
                        top: cy - half - 0.5,
                        right: cx + half,
                        bottom: cy + half,
                    };
                    let utf16: Vec<u16> = "P".encode_utf16().collect();
                    ctx.DrawText(
                        &utf16,
                        &self.widget_primary_fmt,
                        &p_rect,
                        &text_brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    continue;
                }

                if let Some(sub) = &w.model.secondary_text {
                    let top_rect = D2D_RECT_F {
                        left: w.left,
                        top: w.top + 4.0,
                        right: w.left + w.width,
                        bottom: w.top + w.height * 0.56,
                    };
                    let bot_rect = D2D_RECT_F {
                        left: w.left,
                        top: w.top + w.height * 0.50,
                        right: w.left + w.width,
                        bottom: w.top + w.height - 4.0,
                    };
                    let primary_u16: Vec<u16> = w.model.primary_text.encode_utf16().collect();
                    let sub_u16: Vec<u16> = sub.encode_utf16().collect();
                    if !primary_u16.is_empty() {
                        ctx.DrawText(
                            &primary_u16,
                            &self.widget_primary_fmt,
                            &top_rect,
                            &text_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    if !sub_u16.is_empty() {
                        ctx.DrawText(
                            &sub_u16,
                            &self.widget_secondary_fmt,
                            &bot_rect,
                            &muted_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                } else {
                    let rect = D2D_RECT_F {
                        left: w.left,
                        top: w.top,
                        right: w.left + w.width,
                        bottom: w.top + w.height,
                    };
                    let utf16: Vec<u16> = w.model.primary_text.encode_utf16().collect();
                    if !utf16.is_empty() {
                        ctx.DrawText(
                            &utf16,
                            &self.widget_primary_fmt,
                            &rect,
                            &text_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }

            // 4. Draw floating macOS-style tooltip above hovered app icon OR hovered widget.
            if extras.show_tooltip {
                let tooltip_target: Option<(f32, f32, String)> = if let Some(idx) = extras.hovered_item {
                    layout
                        .items
                        .get(idx)
                        .zip(items.get(idx))
                        .map(|(slot, item)| (slot.center_x, slot.bottom_y - slot.size, item.name.clone()))
                } else if let Some(w_idx) = extras.hovered_widget {
                    layout.widgets.get(w_idx).map(|w| {
                        let label = match w.model.widget_id.as_str() {
                            "start" => "开始",
                            "search" => "搜索",
                            "sysmon" => "任务管理器",
                            "media" => "播放 / 暂停",
                            "volume" => "滚轮调音量 · 点击静音",
                            "tray" => "隐藏的图标",
                            "pixpin" => "PixPin 截图",
                            "ime" => "输入法（点击切换）",
                            "clock" => "日历与通知",
                            other => other,
                        };
                        (w.left + w.width * 0.5, w.top, label.to_string())
                    })
                } else {
                    None
                };

                if let Some((anchor_cx, anchor_top, label)) = tooltip_target {
                    let est_w: f32 = label
                        .chars()
                        .map(|c| if c.is_ascii() { 7.2 } else { 13.0 })
                        .sum::<f32>()
                        + 24.0;
                    let label_w = est_w.clamp(52.0, 220.0);
                    let label_h = 24.0;
                    let tip_rect = D2D_RECT_F {
                        left: anchor_cx - label_w * 0.5,
                        top: (anchor_top - label_h - 10.0).max(4.0),
                        right: anchor_cx + label_w * 0.5,
                        bottom: (anchor_top - 10.0).max(4.0 + label_h),
                    };
                    let tip_pill = D2D1_ROUNDED_RECT {
                        rect: tip_rect,
                        radiusX: 8.0,
                        radiusY: 8.0,
                    };
                    ctx.FillRoundedRectangle(&tip_pill, &tooltip_bg_brush);
                    ctx.DrawRoundedRectangle(&tip_pill, &border_brush, 0.8, None);
                    let utf16: Vec<u16> = label.encode_utf16().collect();
                    if !utf16.is_empty() {
                        ctx.DrawText(
                            &utf16,
                            &self.tooltip_text_format,
                            &tip_rect,
                            &text_brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }

            ctx.EndDraw(None, None)
                .map_err(|e| RenderError::Present(format!("EndDraw: {e}")))?;
            self.swap_chain
                .Present(1, DXGI_PRESENT(0))
                .ok()
                .map_err(|e| RenderError::Present(format!("Present: {e}")))?;
        }

        Ok(())
    }
}

fn rgba(c: [f32; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c[0],
        g: c[1],
        b: c[2],
        a: c[3],
    }
}
