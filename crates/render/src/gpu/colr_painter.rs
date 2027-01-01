//! 原生 `COLRv0` / `COLRv1` 彩色字形光栅化器（实现 `skrifa::color::ColorPainter`，`#![forbid(unsafe_code)]`）。
//!
//! 完整支持嵌套仿射变换、嵌套裁剪掩码（字形轮廓与裁剪盒）、`Solid`（含 `0xFFFF` 前景色）、
//! `LinearGradient`、`RadialGradient`（负半径截断与双根选取）、`SweepGradient`（Y 向下顺时针角度对齐），
//! 以及 OpenType `COLRv1` 全部 28 种 `CompositeMode`（Porter-Duff + W3C 可分离与 HSL 不可分离混合）。

use skrifa::color::{Brush, ColorGlyph, ColorPainter, ColorStop, CompositeMode, Extend, Transform};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::raw::types::BoundingBox;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use vello_common::kurbo::{Affine, BezPath, Point, Rect, Shape};
use vello_common::peniko::Fill;
use vello_common::strip_generator::{StripGenerator, StripStorage};

use super::super::atlas_pool::MAX_TILE_DIM;
use super::super::glyph_outline::blit_strips_u8;
use super::{RasterizedColorTile, pack_padded_rgba8, premul_u8};

/// `COLRv1` 嵌套图层与裁剪栈安全上限，防止恶意/损坏字体耗尽内存。
const MAX_COLR_STACK_DEPTH: usize = 32;

/// `COLR` 光栅化结果。
pub(in super::super) enum ColrRasterOutcome {
    /// 字体该字形无 `COLR` 条目。
    NotColr,
    /// 存在 `COLR` 条目但无可见墨迹（如空白字符）。
    Empty,
    /// 光栅化成功，产出带 1px 透明保护环的预乘 RGBA8 瓦片。
    Rendered(RasterizedColorTile),
    /// 瓦片超过单页上限（`> 256px`）或字体表异常，由调用方决定回退路径。
    TooLargeOrFailed,
}

/// 通过自研 `skrifa::color::ColorPainter` 将 `COLRv0`/`COLRv1` 字形光栅化为预乘 RGBA8 瓦片。
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn try_rasterize_colr_glyph(
    font_ref: &FontRef<'_>,
    glyph_id: u32,
    phys_size: f32,
    skew_tan: f32,
    skrifa_coords: &[NormalizedCoord],
    context_color: [u8; 4],
    strip_gen: &mut StripGenerator,
    strip_storage: &mut StripStorage,
) -> ColrRasterOutcome {
    let Some(color_glyph) = font_ref.color_glyphs().get(GlyphId::from(glyph_id)) else {
        return ColrRasterOutcome::NotColr;
    };
    let Ok(head) = font_ref.head() else {
        return ColrRasterOutcome::TooLargeOrFailed;
    };
    let upem = f32::from(head.units_per_em());
    if !(upem.is_finite() && upem > 0.0 && phys_size.is_finite() && phys_size > 0.0) {
        return ColrRasterOutcome::TooLargeOrFailed;
    }

    let location = LocationRef::new(skrifa_coords);
    let font_scale = f64::from(phys_size / upem);
    // 字体 Y 向上 -> 屏幕 Y 向下，再施加可选合成水平斜切（与单色轮廓同向）。
    let base_linear = if skew_tan.is_finite() && skew_tan != 0.0 {
        Affine::skew(-f64::from(skew_tan), 0.0) * Affine::scale_non_uniform(font_scale, -font_scale)
    } else {
        Affine::scale_non_uniform(font_scale, -font_scale)
    };

    // 优先采用 COLRv1 显式 `ClipBox`，否则遍历色层轮廓求保守外接盒。
    let font_bbox = if let Some(cb) = color_glyph.bounding_box(location, Size::unscaled()) {
        Some(Rect::new(
            f64::from(cb.x_min),
            f64::from(cb.y_min),
            f64::from(cb.x_max),
            f64::from(cb.y_max),
        ))
    } else {
        match extract_colr_bounds(font_ref, &color_glyph, location) {
            Ok(bbox) => bbox,
            Err(()) => return ColrRasterOutcome::TooLargeOrFailed,
        }
    };

    let Some(font_bbox) = font_bbox else {
        return ColrRasterOutcome::Empty;
    };
    let screen_bbox = base_linear.transform_rect_bbox(font_bbox);
    if !(screen_bbox.x0.is_finite()
        && screen_bbox.y0.is_finite()
        && screen_bbox.x1.is_finite()
        && screen_bbox.y1.is_finite())
    {
        return ColrRasterOutcome::TooLargeOrFailed;
    }
    if screen_bbox.width() <= 0.0 || screen_bbox.height() <= 0.0 {
        return ColrRasterOutcome::Empty;
    }

    let min_x = screen_bbox.x0.floor() as i64;
    let min_y = screen_bbox.y0.floor() as i64;
    let max_x = screen_bbox.x1.ceil() as i64;
    let max_y = screen_bbox.y1.ceil() as i64;
    let w_i64 = max_x.saturating_sub(min_x);
    let h_i64 = max_y.saturating_sub(min_y);
    if w_i64 <= 0 || h_i64 <= 0 {
        return ColrRasterOutcome::Empty;
    }
    if w_i64 > i64::from(MAX_TILE_DIM) || h_i64 > i64::from(MAX_TILE_DIM) {
        return ColrRasterOutcome::TooLargeOrFailed;
    }

    let w = w_i64 as u16;
    let h = h_i64 as u16;
    let root_transform = Affine::translate((-min_x as f64, -min_y as f64)) * base_linear;

    let mut painter = ZenColrPainter::new(
        font_ref,
        location,
        context_color,
        w,
        h,
        root_transform,
        strip_gen,
        strip_storage,
    );
    let paint_res = color_glyph.paint(location, &mut painter);
    painter.finish_unbalanced_stacks();
    if paint_res.is_err() {
        return ColrRasterOutcome::TooLargeOrFailed;
    }

    let pixels = painter.into_rgba_premul();
    let padded_rgba = pack_padded_rgba8(&pixels, w, h);
    let dest_rel_bounds = [
        min_x as f32,
        min_y as f32,
        (min_x + i64::from(w)) as f32,
        (min_y + i64::from(h)) as f32,
    ];
    ColrRasterOutcome::Rendered(RasterizedColorTile {
        content_w: w,
        content_h: h,
        dest_rel_bounds,
        use_linear: false,
        padded_rgba,
    })
}

#[derive(Default)]
struct SimpleOutlinePen {
    path: BezPath,
}

impl OutlinePen for SimpleOutlinePen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.move_to((f64::from(x), f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.line_to((f64::from(x), f64::from(y)));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.path.quad_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(x), f64::from(y)),
        );
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path.curve_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(cx1), f64::from(cy1)),
            (f64::from(x), f64::from(y)),
        );
    }
    fn close(&mut self) {
        self.path.close_path();
    }
}

fn colr_transform_to_affine(t: Transform) -> Affine {
    Affine::new([
        f64::from(t.xx),
        f64::from(t.yx),
        f64::from(t.xy),
        f64::from(t.yy),
        f64::from(t.dx),
        f64::from(t.dy),
    ])
}

struct ColrBoundsExtractor<'a> {
    outlines: OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    transforms: Vec<Affine>,
    ignored_transforms: u32,
    clip_stack: Vec<Rect>,
    ignored_clips: u32,
    bbox: Option<Rect>,
    pen: SimpleOutlinePen,
}

fn extract_colr_bounds<'a>(
    font_ref: &'a FontRef<'a>,
    color_glyph: &ColorGlyph<'a>,
    location: LocationRef<'a>,
) -> Result<Option<Rect>, ()> {
    let mut ext = ColrBoundsExtractor {
        outlines: font_ref.outline_glyphs(),
        location,
        transforms: vec![Affine::IDENTITY],
        ignored_transforms: 0,
        clip_stack: Vec::new(),
        ignored_clips: 0,
        bbox: None,
        pen: SimpleOutlinePen::default(),
    };
    color_glyph.paint(location, &mut ext).map_err(|_| ())?;
    Ok(ext.bbox)
}

impl ColrBoundsExtractor<'_> {
    fn cur_transform(&self) -> Affine {
        self.transforms.last().copied().unwrap_or(Affine::IDENTITY)
    }

    fn push_clip_rect(&mut self, rect: Rect) {
        if self.clip_stack.len() >= MAX_COLR_STACK_DEPTH {
            self.ignored_clips = self.ignored_clips.saturating_add(1);
            return;
        }
        let active = self
            .clip_stack
            .last()
            .copied()
            .map_or(rect, |parent| parent.intersect(rect));
        if active.width() > 0.0 && active.height() > 0.0 {
            self.bbox = Some(self.bbox.map_or(active, |b| b.union(active)));
        }
        self.clip_stack.push(active);
    }
}

impl ColorPainter for ColrBoundsExtractor<'_> {
    fn push_transform(&mut self, transform: Transform) {
        if self.transforms.len() >= MAX_COLR_STACK_DEPTH * 2 {
            self.ignored_transforms = self.ignored_transforms.saturating_add(1);
            return;
        }
        let next = self.cur_transform() * colr_transform_to_affine(transform);
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.ignored_transforms > 0 {
            self.ignored_transforms -= 1;
            return;
        }
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        self.pen.path.truncate(0);
        let rect = if let Some(outline) = self.outlines.get(glyph_id)
            && outline
                .draw(
                    DrawSettings::unhinted(Size::unscaled(), self.location),
                    &mut self.pen,
                )
                .is_ok()
            && !self.pen.path.elements().is_empty()
        {
            self.cur_transform()
                .transform_rect_bbox(self.pen.path.bounding_box())
        } else {
            Rect::ZERO
        };
        self.push_clip_rect(rect);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let r = Rect::new(
            f64::from(clip_box.x_min),
            f64::from(clip_box.y_min),
            f64::from(clip_box.x_max),
            f64::from(clip_box.y_max),
        );
        self.push_clip_rect(self.cur_transform().transform_rect_bbox(r));
    }

    fn pop_clip(&mut self) {
        if self.ignored_clips > 0 {
            self.ignored_clips -= 1;
            return;
        }
        self.clip_stack.pop();
    }

    fn fill(&mut self, _brush: Brush<'_>) {}
    fn push_layer(&mut self, _composite_mode: CompositeMode) {}
}

struct ColrLayer {
    canvas: Vec<[f32; 4]>,
    mode: CompositeMode,
}

struct ZenColrPainter<'a, 'b> {
    font_ref: &'a FontRef<'a>,
    outlines: OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    context_color: [f32; 4],
    w: u16,
    h: u16,
    transforms: Vec<Affine>,
    ignored_transforms: u32,
    /// 每一层裁剪保存与父层交集后的全瓦片 `[0..=255]` 覆盖率掩码。
    clips: Vec<Vec<u8>>,
    ignored_clips: u32,
    /// 当前活跃画布（浮点预乘 RGBA，避免多层合成累积 8-bit 舍入漂移）。
    canvas: Vec<[f32; 4]>,
    layers: Vec<ColrLayer>,
    ignored_layers: u32,
    pen: SimpleOutlinePen,
    strip_gen: &'b mut StripGenerator,
    strip_storage: &'b mut StripStorage,
}

impl<'a, 'b> ZenColrPainter<'a, 'b> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        font_ref: &'a FontRef<'a>,
        location: LocationRef<'a>,
        context_color: [u8; 4],
        w: u16,
        h: u16,
        root_transform: Affine,
        strip_gen: &'b mut StripGenerator,
        strip_storage: &'b mut StripStorage,
    ) -> Self {
        let pixel_count = usize::from(w) * usize::from(h);
        Self {
            font_ref,
            outlines: font_ref.outline_glyphs(),
            location,
            context_color: [
                f32::from(context_color[0]) / 255.0,
                f32::from(context_color[1]) / 255.0,
                f32::from(context_color[2]) / 255.0,
                f32::from(context_color[3]) / 255.0,
            ],
            w,
            h,
            transforms: vec![root_transform],
            ignored_transforms: 0,
            clips: Vec::new(),
            ignored_clips: 0,
            canvas: vec![[0.0; 4]; pixel_count],
            layers: Vec::new(),
            ignored_layers: 0,
            pen: SimpleOutlinePen::default(),
            strip_gen,
            strip_storage,
        }
    }

    fn cur_transform(&self) -> Affine {
        self.transforms.last().copied().unwrap_or(Affine::IDENTITY)
    }

    fn finish_unbalanced_stacks(&mut self) {
        self.clips.clear();
        self.ignored_clips = 0;
        self.ignored_layers = 0;
        while !self.layers.is_empty() {
            self.pop_layer();
        }
    }

    fn into_rgba_premul(self) -> Vec<u8> {
        let mut out = vec![0_u8; self.canvas.len() * 4];
        for (i, &[r, g, b, a]) in self.canvas.iter().enumerate() {
            let a_c = a.clamp(0.0, 1.0);
            let a_u8 = (a_c * 255.0).round() as u8;
            let off = i * 4;
            out[off] = (r.clamp(0.0, a_c) * 255.0).round().min(f32::from(a_u8)) as u8;
            out[off + 1] = (g.clamp(0.0, a_c) * 255.0).round().min(f32::from(a_u8)) as u8;
            out[off + 2] = (b.clamp(0.0, a_c) * 255.0).round().min(f32::from(a_u8)) as u8;
            out[off + 3] = a_u8;
        }
        out
    }

    /// 返回直通 `[r, g, b, a]`（已乘 `alpha`）。
    fn palette_color_straight(&self, palette_index: u16, alpha: f32) -> [f32; 4] {
        let a_scale = alpha.clamp(0.0, 1.0);
        if palette_index == u16::MAX {
            return [
                self.context_color[0],
                self.context_color[1],
                self.context_color[2],
                (self.context_color[3] * a_scale).clamp(0.0, 1.0),
            ];
        }
        let Ok(cpal) = self.font_ref.cpal() else {
            return [0.0, 0.0, 0.0, a_scale];
        };
        if palette_index >= cpal.num_palette_entries() {
            return [0.0, 0.0, 0.0, a_scale];
        }
        let Some(Ok(records)) = cpal.color_records_array() else {
            return [0.0, 0.0, 0.0, a_scale];
        };
        let base = cpal
            .color_record_indices()
            .first()
            .map_or(0, |idx| usize::from(idx.get()));
        let Some(rec) = base
            .checked_add(usize::from(palette_index))
            .and_then(|idx| records.get(idx))
        else {
            return [0.0, 0.0, 0.0, a_scale];
        };
        [
            f32::from(rec.red) / 255.0,
            f32::from(rec.green) / 255.0,
            f32::from(rec.blue) / 255.0,
            (f32::from(rec.alpha) / 255.0 * a_scale).clamp(0.0, 1.0),
        ]
    }

    fn resolve_stops_premul(&self, stops: &[ColorStop]) -> Vec<(f32, [f32; 4])> {
        let mut out: Vec<(f32, [f32; 4])> = stops
            .iter()
            .map(|s| {
                let c = self.palette_color_straight(s.palette_index, s.alpha);
                let pm = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
                (s.offset.clamp(0.0, 1.0), pm)
            })
            .collect();
        if out.is_empty() {
            return out;
        }
        crate::sort_util::sort_by_u64_key(&mut out, |a| {
            u64::from(crate::sort_util::f32_total_key(a.0))
        });
        // COLR 规范：若多个色标位于 offset 1.0，仅保留最后一个。
        while out.len() >= 2 && (out[out.len() - 2].0 - 1.0).abs() <= 1e-6 {
            out.remove(out.len() - 2);
        }
        if out[0].0 > 0.0 {
            let first = out[0].1;
            out.insert(0, (0.0, first));
        }
        if let Some(&last) = out.last()
            && last.0 < 1.0
        {
            out.push((1.0, last.1));
        }
        out
    }

    fn push_mask_from_path(&mut self, path: &BezPath, transform: Affine) {
        if self.clips.len() >= MAX_COLR_STACK_DEPTH {
            self.ignored_clips = self.ignored_clips.saturating_add(1);
            return;
        }
        let pixel_count = usize::from(self.w) * usize::from(self.h);
        let mut mask = vec![0_u8; pixel_count];
        if !path.elements().is_empty() {
            self.strip_gen.reset(self.w, self.h);
            self.strip_storage.clear();
            self.strip_gen.generate_filled_path(
                path.elements().iter().copied(),
                Fill::NonZero,
                transform,
                None,
                self.strip_storage,
                None,
            );
            blit_strips_u8(
                &mut mask,
                usize::from(self.w),
                self.strip_storage,
                0,
                0,
                self.w,
                self.h,
            );
        }
        if let Some(parent) = self.clips.last() {
            for (m, &p) in mask.iter_mut().zip(parent.iter()) {
                *m = premul_u8(*m, p);
            }
        }
        self.clips.push(mask);
    }

    fn blend_pixel_src_over(&mut self, idx: usize, src_pm: [f32; 4], mask_cov: f32) {
        if mask_cov <= 0.0 {
            return;
        }
        let s = [
            src_pm[0] * mask_cov,
            src_pm[1] * mask_cov,
            src_pm[2] * mask_cov,
            src_pm[3] * mask_cov,
        ];
        if s[3] <= 0.0 && s[0] <= 0.0 && s[1] <= 0.0 && s[2] <= 0.0 {
            return;
        }
        let d = self.canvas[idx];
        let inv = (1.0 - s[3]).max(0.0);
        self.canvas[idx] = [
            s[0] + d[0] * inv,
            s[1] + d[1] * inv,
            s[2] + d[2] * inv,
            s[3] + d[3] * inv,
        ];
    }
}

impl ColorPainter for ZenColrPainter<'_, '_> {
    fn push_transform(&mut self, transform: Transform) {
        if self.transforms.len() >= MAX_COLR_STACK_DEPTH * 2 {
            self.ignored_transforms = self.ignored_transforms.saturating_add(1);
            return;
        }
        let next = self.cur_transform() * colr_transform_to_affine(transform);
        self.transforms.push(next);
    }

    fn pop_transform(&mut self) {
        if self.ignored_transforms > 0 {
            self.ignored_transforms -= 1;
            return;
        }
        if self.transforms.len() > 1 {
            self.transforms.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        self.pen.path.truncate(0);
        if let Some(outline) = self.outlines.get(glyph_id)
            && outline
                .draw(
                    DrawSettings::unhinted(Size::unscaled(), self.location),
                    &mut self.pen,
                )
                .is_err()
        {
            self.pen.path.truncate(0);
        }
        let path = self.pen.path.clone();
        let xf = self.cur_transform();
        self.push_mask_from_path(&path, xf);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let r = Rect::new(
            f64::from(clip_box.x_min),
            f64::from(clip_box.y_min),
            f64::from(clip_box.x_max),
            f64::from(clip_box.y_max),
        );
        let mut path = BezPath::new();
        path.extend(r.path_elements(0.1));
        let xf = self.cur_transform();
        self.push_mask_from_path(&path, xf);
    }

    fn pop_clip(&mut self) {
        if self.ignored_clips > 0 {
            self.ignored_clips -= 1;
            return;
        }
        self.clips.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let w = usize::from(self.w);
        let h = usize::from(self.h);
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                let c = self.palette_color_straight(palette_index, alpha);
                let pm = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
                if let Some(mask) = self.clips.last().cloned() {
                    for (idx, &m) in mask.iter().enumerate() {
                        if m > 0 {
                            self.blend_pixel_src_over(idx, pm, f32::from(m) / 255.0);
                        }
                    }
                } else {
                    for idx in 0..(w * h) {
                        self.blend_pixel_src_over(idx, pm, 1.0);
                    }
                }
            }
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => {
                let stops = self.resolve_stops_premul(color_stops);
                if stops.is_empty() {
                    return;
                }
                let xf = self.cur_transform();
                let det = xf.determinant();
                if !det.is_finite() || det.abs() < 1e-12 {
                    return;
                }
                let inv = xf.inverse();
                let dx = f64::from(p1.x - p0.x);
                let dy = f64::from(p1.y - p0.y);
                let len_sq = dx * dx + dy * dy;
                let mask = self.clips.last().cloned();
                for py in 0..h {
                    for px in 0..w {
                        let idx = py * w + px;
                        let cov = match &mask {
                            Some(m) if m[idx] == 0 => continue,
                            Some(m) => f32::from(m[idx]) / 255.0,
                            None => 1.0,
                        };
                        let pm = if stops.len() == 1 || len_sq <= 1e-12 {
                            stops.last().expect("non-empty").1
                        } else {
                            let pt = inv * Point::new(px as f64 + 0.5, py as f64 + 0.5);
                            let t = ((pt.x - f64::from(p0.x)) * dx + (pt.y - f64::from(p0.y)) * dy)
                                / len_sq;
                            eval_stops_premul(&stops, apply_extend(t as f32, extend))
                        };
                        self.blend_pixel_src_over(idx, pm, cov);
                    }
                }
            }
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => {
                let stops = self.resolve_stops_premul(color_stops);
                if stops.is_empty() {
                    return;
                }
                let xf = self.cur_transform();
                let det = xf.determinant();
                if !det.is_finite() || det.abs() < 1e-12 {
                    return;
                }
                let inv = xf.inverse();
                let mask = self.clips.last().cloned();
                let cdx = f64::from(c1.x - c0.x);
                let cdy = f64::from(c1.y - c0.y);
                let dr = f64::from(r1 - r0);
                let r0_64 = f64::from(r0);
                let a_coeff = cdx * cdx + cdy * cdy - dr * dr;
                for py in 0..h {
                    for px in 0..w {
                        let idx = py * w + px;
                        let cov = match &mask {
                            Some(m) if m[idx] == 0 => continue,
                            Some(m) => f32::from(m[idx]) / 255.0,
                            None => 1.0,
                        };
                        let pt = inv * Point::new(px as f64 + 0.5, py as f64 + 0.5);
                        let Some(t) = eval_radial_t(
                            pt.x - f64::from(c0.x),
                            pt.y - f64::from(c0.y),
                            cdx,
                            cdy,
                            r0_64,
                            dr,
                            a_coeff,
                        ) else {
                            continue;
                        };
                        let pm = eval_stops_premul(&stops, apply_extend(t as f32, extend));
                        self.blend_pixel_src_over(idx, pm, cov);
                    }
                }
            }
            Brush::SweepGradient {
                c0,
                start_angle,
                end_angle,
                color_stops,
                extend,
            } => {
                let stops = self.resolve_stops_premul(color_stops);
                if stops.is_empty() {
                    return;
                }
                let xf = self.cur_transform();
                let det = xf.determinant();
                if !det.is_finite() || det.abs() < 1e-12 {
                    return;
                }
                let inv = xf.inverse();
                let mask = self.clips.last().cloned();
                let span = end_angle - start_angle;
                if !(start_angle.is_finite() && end_angle.is_finite() && span.is_finite()) {
                    return;
                }
                let zero_span = span.abs() < 1e-6;
                if zero_span && !matches!(extend, Extend::Pad) {
                    return;
                }
                let a0 = start_angle.rem_euclid(360.0);
                let direct_pad = matches!(extend, Extend::Pad) && a0 + span <= 360.0;
                for py in 0..h {
                    for px in 0..w {
                        let idx = py * w + px;
                        let cov = match &mask {
                            Some(m) if m[idx] == 0 => continue,
                            Some(m) => f32::from(m[idx]) / 255.0,
                            None => 1.0,
                        };
                        let pt = inv * Point::new(px as f64 + 0.5, py as f64 + 0.5);
                        // `skrifa` 将 Sweep 角度归一为 Y 向下顺时针度数；字体坐标 Y 向上，故取 `c0.y - pt.y` 对齐。
                        let deg = ((f64::from(c0.y) - pt.y)
                            .atan2(pt.x - f64::from(c0.x))
                            .to_degrees() as f32)
                            .rem_euclid(360.0);
                        let pm =
                            eval_sweep_color(deg, a0, span, zero_span, direct_pad, extend, &stops);
                        self.blend_pixel_src_over(idx, pm, cov);
                    }
                }
            }
        }
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        if self.layers.len() >= MAX_COLR_STACK_DEPTH {
            self.ignored_layers = self.ignored_layers.saturating_add(1);
            return;
        }
        let len = self.canvas.len();
        let saved = std::mem::replace(&mut self.canvas, vec![[0.0; 4]; len]);
        self.layers.push(ColrLayer {
            canvas: saved,
            mode: composite_mode,
        });
    }

    fn pop_layer(&mut self) {
        if self.ignored_layers > 0 {
            self.ignored_layers -= 1;
            return;
        }
        let Some(parent) = self.layers.pop() else {
            return;
        };
        let src = std::mem::replace(&mut self.canvas, parent.canvas);
        for (dst_px, &src_px) in self.canvas.iter_mut().zip(src.iter()) {
            *dst_px = composite_colr_pixel(src_px, *dst_px, parent.mode);
        }
    }
}

fn eval_radial_t(px: f64, py: f64, cdx: f64, cdy: f64, r0: f64, dr: f64, a: f64) -> Option<f64> {
    let b = -(px * cdx + py * cdy + r0 * dr);
    let c = px * px + py * py - r0 * r0;
    if a.abs() <= 1e-12 {
        if b.abs() <= 1e-12 {
            return None;
        }
        let t = -c / (2.0 * b);
        return (r0 + t * dr >= 0.0).then_some(t);
    }
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let sqrt_d = disc.sqrt();
    let t_hi = (-b + sqrt_d) / a;
    let t_lo = (-b - sqrt_d) / a;
    // OpenType COLRv1 规定选取满足 `r(t) = r0 + t*dr >= 0` 的较大实根。
    let (first, second) = if t_hi >= t_lo {
        (t_hi, t_lo)
    } else {
        (t_lo, t_hi)
    };
    if r0 + first * dr >= 0.0 {
        Some(first)
    } else if r0 + second * dr >= 0.0 {
        Some(second)
    } else {
        None
    }
}

#[inline]
fn apply_extend(t: f32, extend: Extend) -> f32 {
    if !t.is_finite() {
        return 0.0;
    }
    match extend {
        Extend::Pad => t.clamp(0.0, 1.0),
        Extend::Repeat => t.rem_euclid(1.0),
        Extend::Reflect => {
            let p = t.rem_euclid(2.0);
            if p <= 1.0 { p } else { 2.0 - p }
        }
        _ => t.clamp(0.0, 1.0),
    }
}

fn eval_stops_premul(stops: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
    if stops.len() == 1 || t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if t <= t1 {
            let denom = t1 - t0;
            if denom <= 1e-6 {
                return c1;
            }
            let f = ((t - t0) / denom).clamp(0.0, 1.0);
            return [
                c0[0] + (c1[0] - c0[0]) * f,
                c0[1] + (c1[1] - c0[1]) * f,
                c0[2] + (c1[2] - c0[2]) * f,
                c0[3] + (c1[3] - c0[3]) * f,
            ];
        }
    }
    last.1
}

/// OpenType `COLRv1` 全套 Porter-Duff + W3C 混合模式合成（输入/输出均为浮点预乘 RGBA）。
fn composite_colr_pixel(s: [f32; 4], d: [f32; 4], mode: CompositeMode) -> [f32; 4] {
    let sa = s[3].clamp(0.0, 1.0);
    let da = d[3].clamp(0.0, 1.0);
    let porter_duff = |fs: f32, fd: f32| -> [f32; 4] {
        [
            (s[0] * fs + d[0] * fd).clamp(0.0, 1.0),
            (s[1] * fs + d[1] * fd).clamp(0.0, 1.0),
            (s[2] * fs + d[2] * fd).clamp(0.0, 1.0),
            (sa * fs + da * fd).clamp(0.0, 1.0),
        ]
    };
    match mode {
        CompositeMode::Clear => [0.0; 4],
        CompositeMode::Src => s,
        CompositeMode::Dest => d,
        CompositeMode::SrcOver => porter_duff(1.0, 1.0 - sa),
        CompositeMode::DestOver => porter_duff(1.0 - da, 1.0),
        CompositeMode::SrcIn => porter_duff(da, 0.0),
        CompositeMode::DestIn => porter_duff(0.0, sa),
        CompositeMode::SrcOut => porter_duff(1.0 - da, 0.0),
        CompositeMode::DestOut => porter_duff(0.0, 1.0 - sa),
        CompositeMode::SrcAtop => porter_duff(da, 1.0 - sa),
        CompositeMode::DestAtop => porter_duff(1.0 - da, sa),
        CompositeMode::Xor => porter_duff(1.0 - da, 1.0 - sa),
        CompositeMode::Plus => porter_duff(1.0, 1.0),
        _ => {
            if sa <= 0.0 {
                return d;
            }
            if da <= 0.0 {
                return s;
            }
            let cs = [
                (s[0] / sa).clamp(0.0, 1.0),
                (s[1] / sa).clamp(0.0, 1.0),
                (s[2] / sa).clamp(0.0, 1.0),
            ];
            let cd = [
                (d[0] / da).clamp(0.0, 1.0),
                (d[1] / da).clamp(0.0, 1.0),
                (d[2] / da).clamp(0.0, 1.0),
            ];
            let b = eval_w3c_blend(cs, cd, mode);
            let out_a = (sa + da - sa * da).clamp(0.0, 1.0);
            let mut out = [0.0, 0.0, 0.0, out_a];
            for c in 0..3 {
                out[c] = (s[c] * (1.0 - da) + d[c] * (1.0 - sa) + sa * da * b[c]).clamp(0.0, out_a);
            }
            out
        }
    }
}

fn eval_w3c_blend(s: [f32; 3], d: [f32; 3], mode: CompositeMode) -> [f32; 3] {
    let sep = |f: fn(f32, f32) -> f32| [f(s[0], d[0]), f(s[1], d[1]), f(s[2], d[2])];
    match mode {
        CompositeMode::Screen => sep(|sc, dc| sc + dc - sc * dc),
        CompositeMode::Overlay => sep(|sc, dc| hard_light(dc, sc)),
        CompositeMode::Darken => sep(f32::min),
        CompositeMode::Lighten => sep(f32::max),
        CompositeMode::ColorDodge => sep(|sc, dc| {
            if dc <= 0.0 {
                0.0
            } else if sc >= 1.0 {
                1.0
            } else {
                (dc / (1.0 - sc)).min(1.0)
            }
        }),
        CompositeMode::ColorBurn => sep(|sc, dc| {
            if dc >= 1.0 {
                1.0
            } else if sc <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - dc) / sc).min(1.0)
            }
        }),
        CompositeMode::HardLight => sep(hard_light),
        CompositeMode::SoftLight => sep(|sc, dc| {
            if sc <= 0.5 {
                dc - (1.0 - 2.0 * sc) * dc * (1.0 - dc)
            } else {
                let d_fn = if dc <= 0.25 {
                    ((16.0 * dc - 12.0) * dc + 4.0) * dc
                } else {
                    dc.sqrt()
                };
                dc + (2.0 * sc - 1.0) * (d_fn - dc)
            }
        }),
        CompositeMode::Difference => sep(|sc, dc| (dc - sc).abs()),
        CompositeMode::Exclusion => sep(|sc, dc| dc + sc - 2.0 * dc * sc),
        CompositeMode::Multiply => sep(|sc, dc| sc * dc),
        CompositeMode::HslHue => set_lum(set_sat(s, sat(d)), lum(d)),
        CompositeMode::HslSaturation => set_lum(set_sat(d, sat(s)), lum(d)),
        CompositeMode::HslColor => set_lum(s, lum(d)),
        CompositeMode::HslLuminosity => set_lum(d, lum(s)),
        _ => s,
    }
}

#[inline]
fn hard_light(sc: f32, dc: f32) -> f32 {
    if sc <= 0.5 {
        2.0 * sc * dc
    } else {
        1.0 - 2.0 * (1.0 - sc) * (1.0 - dc)
    }
}

#[inline]
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

#[inline]
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn clip_color(mut c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    if n < 0.0 && (l - n) > 1e-6 {
        for v in &mut c {
            *v = l + ((*v - l) * l) / (l - n);
        }
    }
    if x > 1.0 && (x - l) > 1e-6 {
        for v in &mut c {
            *v = l + ((*v - l) * (1.0 - l)) / (x - l);
        }
    }
    [
        c[0].clamp(0.0, 1.0),
        c[1].clamp(0.0, 1.0),
        c[2].clamp(0.0, 1.0),
    ]
}

fn set_lum(c: [f32; 3], target_l: f32) -> [f32; 3] {
    let d = target_l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn set_sat(mut c: [f32; 3], s: f32) -> [f32; 3] {
    let mut idx = [0usize, 1, 2];
    if c[idx[0]].total_cmp(&c[idx[1]]).is_gt() {
        idx.swap(0, 1);
    }
    if c[idx[1]].total_cmp(&c[idx[2]]).is_gt() {
        idx.swap(1, 2);
    }
    if c[idx[0]].total_cmp(&c[idx[1]]).is_gt() {
        idx.swap(0, 1);
    }
    let (i_min, i_mid, i_max) = (idx[0], idx[1], idx[2]);
    if c[i_max] > c[i_min] {
        c[i_mid] = ((c[i_mid] - c[i_min]) * s) / (c[i_max] - c[i_min]);
        c[i_max] = s;
    } else {
        c[i_mid] = 0.0;
        c[i_max] = 0.0;
    }
    c[i_min] = 0.0;
    c
}

/// 统一求值 COLRv1 Sweep 渐变色标（支持 `start_angle`/`end_angle` 跨 `0°/360°` 接缝及越界区间）。
#[inline]
fn eval_sweep_color(
    deg: f32,
    a0: f32,
    span: f32,
    zero_span: bool,
    direct_pad: bool,
    extend: Extend,
    stops: &[(f32, [f32; 4])],
) -> [f32; 4] {
    if zero_span {
        return if deg < a0 {
            stops[0].1
        } else {
            stops[stops.len() - 1].1
        };
    }
    let t = if direct_pad {
        (deg - a0) / span
    } else {
        (deg - a0).rem_euclid(360.0) / span
    };
    eval_stops_premul(stops, apply_extend(t, extend))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweep_gradient_handles_out_of_range_and_seam_crossing_angles() {
        let stops = vec![(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])];

        // 1. `startAngle = -1.5, endAngle = -1.0` -> skrifa 归一到 `[360, 450]`（`span = 90`）。
        let a0 = 360.0_f32.rem_euclid(360.0);
        let c30 = eval_sweep_color(
            30.0,
            a0,
            90.0,
            false,
            a0 + 90.0 <= 360.0,
            Extend::Pad,
            &stops,
        );
        assert!((c30[0] - (2.0 / 3.0)).abs() < 1e-4 && (c30[2] - (1.0 / 3.0)).abs() < 1e-4);

        // 2. 跨 0°/360° 接缝 `[300, 420]`（`span = 120`）：`deg = 30°` 位于 `rel = 90°` -> `t = 0.75`。
        let a0 = 300.0_f32.rem_euclid(360.0);
        let c30 = eval_sweep_color(
            30.0,
            a0,
            120.0,
            false,
            a0 + 120.0 <= 360.0,
            Extend::Pad,
            &stops,
        );
        assert!((c30[0] - 0.25).abs() < 1e-4 && (c30[2] - 0.75).abs() < 1e-4);
        // `Repeat` 模式下 `deg = 180°` -> `rel = 240°` -> `t = 2.0 -> 0.0`（首色标红）。
        let c180 = eval_sweep_color(180.0, a0, 120.0, false, false, Extend::Repeat, &stops);
        assert!((c180[0] - 1.0).abs() < 1e-4 && c180[2].abs() < 1e-4);

        // 3. 零跨度 Pad：`start_angle = 450°` 归一为 `90°`，`deg = 30°` 取首色，`deg = 120°` 取尾色。
        let a0 = 450.0_f32.rem_euclid(360.0);
        assert_eq!(
            eval_sweep_color(30.0, a0, 0.0, true, true, Extend::Pad, &stops),
            stops[0].1
        );
        assert_eq!(
            eval_sweep_color(120.0, a0, 0.0, true, true, Extend::Pad, &stops),
            stops[1].1
        );
    }

    #[test]
    fn malformed_cyclic_colrv1_paint_graph_returns_failed_not_empty_or_rendered() {
        // 构造最小合法 SFNT，其中 COLRv1 PaintColrGlyph 指向自身形成环，触发 `PaintError::PaintCycleDetected`。
        fn push_be16(v: &mut Vec<u8>, x: u16) {
            v.extend_from_slice(&x.to_be_bytes());
        }
        fn push_be32(v: &mut Vec<u8>, x: u32) {
            v.extend_from_slice(&x.to_be_bytes());
        }
        fn push_be24(v: &mut Vec<u8>, x: u32) {
            let b = x.to_be_bytes();
            v.extend_from_slice(&b[1..4]);
        }

        let mut head = vec![0_u8; 54];
        head[0..4].copy_from_slice(&0x0001_0000_u32.to_be_bytes());
        head[12..16].copy_from_slice(&0x5F0F_3CF5_u32.to_be_bytes());
        head[18..20].copy_from_slice(&1000_u16.to_be_bytes()); // upem = 1000
        let maxp = {
            let mut m = Vec::new();
            push_be32(&mut m, 0x0000_5000);
            push_be16(&mut m, 2); // numGlyphs = 2
            m
        };
        let cpal = {
            let mut c = Vec::new();
            push_be16(&mut c, 0);
            push_be16(&mut c, 1);
            push_be16(&mut c, 1);
            push_be16(&mut c, 1);
            push_be32(&mut c, 14);
            push_be16(&mut c, 0);
            c.extend_from_slice(&[0, 0, 255, 255]);
            c
        };
        // COLR v1: BaseGlyphList 在偏移 34，单条 glyph 1 -> PaintColrGlyph(glyphID = 1) 自环！
        let colr = {
            let mut c = Vec::new();
            push_be16(&mut c, 1); // version = 1
            push_be16(&mut c, 0); // numBaseGlyphRecords
            push_be32(&mut c, 0); // baseGlyphRecordsOffset
            push_be32(&mut c, 0); // layerRecordsOffset
            push_be16(&mut c, 0); // numLayerRecords
            push_be32(&mut c, 34); // baseGlyphListOffset
            push_be32(&mut c, 0); // layerListOffset
            push_be32(&mut c, 0); // clipListOffset
            push_be32(&mut c, 0); // varIndexMapOffset
            push_be32(&mut c, 0); // itemVariationStoreOffset
            debug_assert_eq!(c.len(), 34);
            // BaseGlyphList: count = 1, record { glyphID = 1, paintOffset = 10 }
            push_be32(&mut c, 1);
            push_be16(&mut c, 1);
            push_be32(&mut c, 10);
            // PaintColrGlyph (format = 11) -> glyphID = 1（自环）
            c.push(11);
            push_be16(&mut c, 1);
            // 附加冗余字节确保格式表长度充裕
            push_be24(&mut c, 0);
            c
        };

        let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"COLR", colr),
            (*b"CPAL", cpal),
            (*b"head", head),
            (*b"maxp", maxp),
        ];
        tables.sort_by_key(|(t, _)| *t);
        let n = tables.len() as u16;
        let mut sfnt = Vec::new();
        push_be32(&mut sfnt, 0x0001_0000);
        push_be16(&mut sfnt, n);
        push_be16(&mut sfnt, 64);
        push_be16(&mut sfnt, 2);
        push_be16(&mut sfnt, 0);
        let mut off = 12 + usize::from(n) * 16;
        for (tag, data) in &tables {
            sfnt.extend_from_slice(tag);
            push_be32(&mut sfnt, 0);
            push_be32(&mut sfnt, off as u32);
            push_be32(&mut sfnt, data.len() as u32);
            off += (data.len() + 3) & !3;
        }
        for (_, data) in &tables {
            sfnt.extend_from_slice(data);
            while !sfnt.len().is_multiple_of(4) {
                sfnt.push(0);
            }
        }
        let font_ref = FontRef::from_index(&sfnt, 0).expect("synthetic cyclic colr font");
        let mut strip_gen = StripGenerator::new(64, 64, vello_common::fearless_simd::Level::new());
        let mut strip_storage = StripStorage::default();
        let out = try_rasterize_colr_glyph(
            &font_ref,
            1,
            48.0,
            0.0,
            &[],
            [0, 0, 0, 255],
            &mut strip_gen,
            &mut strip_storage,
        );
        assert!(
            matches!(out, ColrRasterOutcome::TooLargeOrFailed),
            "cyclic COLRv1 paint error must return TooLargeOrFailed instead of Empty/Rendered"
        );
    }
}
