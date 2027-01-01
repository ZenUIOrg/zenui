//! 单色字形轮廓提取、确定性缺字豆腐块（Tofu）与空间 LCD 亚像素覆盖率光栅化原语
//! （`#![forbid(unsafe_code)]`）。
//!
//! 与彩色/位图字形模块解耦，保证关闭 `bitmap-glyphs` 时核心文本与替换标记路径零依赖 PNG 解码器。

use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{
    DrawSettings, Engine, HintingInstance, HintingOptions, OutlinePen, SmoothMode, Target,
};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use vello_common::geometry::RectU16;
use vello_common::kurbo::{
    Affine, BezPath, Cap, Diagonal2, Join, Rect, Shape, Stroke, expand_path,
};
use vello_common::peniko::Fill;
use vello_common::strip::{StripAlphaFillSegment, StripFillSegment, visit_strip_fill_segments};
use vello_common::strip_generator::{StripGenerator, StripStorage};

/// 将确定性缺字替换标记（外框 + 对角线，与 `paint::paint_glyph_fallback` 同源）光栅化为带 1px 保护环的 `R8Unorm` 瓦片。
pub(super) fn rasterize_tofu_mask_tile(
    content_w: u16,
    content_h: u16,
    stroke_w: f32,
    strip_gen: &mut StripGenerator,
    strip_storage: &mut StripStorage,
) -> Vec<u8> {
    let pw = usize::from(content_w) + 2;
    let ph = usize::from(content_h) + 2;
    let mut padded = vec![0_u8; pw * ph];
    let w_f = f64::from(content_w);
    let h_f = f64::from(content_h);
    let sw = f64::from(stroke_w.max(0.5));
    let half = (sw * 0.5).min(w_f * 0.45).min(h_f * 0.45);
    let rect = Rect::new(half, half, (w_f - half).max(half), (h_f - half).max(half));
    let mut path = BezPath::new();
    path.extend(rect.path_elements(0.1));
    path.move_to((rect.x0, rect.y1));
    path.line_to((rect.x1, rect.y0));

    let style = Stroke::new(sw).with_caps(Cap::Butt).with_join(Join::Miter);
    strip_gen.reset(content_w, content_h);
    strip_storage.clear();
    strip_gen.generate_stroked_path(
        path.elements().iter().copied(),
        &style,
        Affine::IDENTITY,
        None,
        strip_storage,
        None,
    );
    blit_strips_u8(&mut padded, pw, strip_storage, 1, 1, content_w, content_h);
    padded
}

/// 将单色字形轮廓按 3× 水平超采样 + 平衡 3-tap FIR 低通滤波光栅化为物理从左到右
/// `(left, center, right)` 空间亚像素覆盖率瓦片（`Rgba8Unorm`，`.rgb` 存物理左/中/右覆盖率，含 1px 保护环）。
///
/// BGR 条纹屏在着色器采样时仅重排空间覆盖率 `cov_rgb = tex.bgr`，前景色严格保持 `(R, G, B)` 通道不变。
#[allow(clippy::too_many_arguments)]
pub(super) fn rasterize_lcd_spatial_tile(
    outline_path: &BezPath,
    min_x: i32,
    min_y: i32,
    w: u16,
    h: u16,
    subpixel_offset: f64,
    strip_gen: &mut StripGenerator,
    strip_storage: &mut StripStorage,
) -> Option<Vec<u8>> {
    // 两侧各扩 1 个完整像素（3 个子像素）以容纳 FIR 滤波裙边。
    let sub_w = w.checked_mul(3)?;
    if sub_w == 0 || h == 0 {
        return None;
    }
    let mut oversampled = vec![0_u8; usize::from(sub_w) * usize::from(h)];
    let xf = Affine::scale_non_uniform(3.0, 1.0)
        * Affine::translate((-f64::from(min_x) + subpixel_offset, -f64::from(min_y)));
    strip_gen.reset(sub_w, h);
    strip_storage.clear();
    strip_gen.generate_filled_path(
        outline_path.elements().iter().copied(),
        Fill::NonZero,
        xf,
        None,
        strip_storage,
        None,
    );
    blit_strips_u8(
        &mut oversampled,
        usize::from(sub_w),
        strip_storage,
        0,
        0,
        sub_w,
        h,
    );

    // 能量守恒 3-tap 平衡 FIR 低通 `[1/4, 2/4, 1/4]`（总权重 1.0，全覆盖区恒保持 `(255, 255, 255)`）。
    let pw = usize::from(w) + 2;
    let ph = usize::from(h) + 2;
    let mut padded = vec![0_u8; pw * ph * 4];
    let sw = usize::from(sub_w);
    for row in 0..usize::from(h) {
        let src_row = &oversampled[row * sw..(row + 1) * sw];
        for px in 0..usize::from(w) {
            let mut cov = [0_u8; 3];
            for (sub, slot) in cov.iter_mut().enumerate() {
                let s_idx = px * 3 + sub;
                let left = if s_idx > 0 {
                    u32::from(src_row[s_idx - 1])
                } else {
                    0
                };
                let center = u32::from(src_row[s_idx]);
                let right = if s_idx + 1 < sw {
                    u32::from(src_row[s_idx + 1])
                } else {
                    0
                };
                *slot = ((left + 2 * center + right + 2) / 4).min(255) as u8;
            }
            let dst_off = ((row + 1) * pw + (px + 1)) * 4;
            padded[dst_off] = cov[0];
            padded[dst_off + 1] = cov[1];
            padded[dst_off + 2] = cov[2];
            padded[dst_off + 3] = 255;
        }
    }
    Some(padded)
}

pub(super) fn blit_strips_u8(
    plane: &mut [u8],
    stride: usize,
    storage: &StripStorage,
    dst_x: u16,
    dst_y: u16,
    w: u16,
    h: u16,
) {
    let tile_bounds = RectU16::new(0, 0, w.div_ceil(4), h.div_ceil(4));
    let alphas = &storage.alphas;
    let ox = usize::from(dst_x);
    let oy = usize::from(dst_y);
    let wu = usize::from(w);
    let hu = usize::from(h);
    let mut pixels_ctx: &mut [u8] = plane;
    visit_strip_fill_segments(
        &storage.strips,
        tile_bounds,
        &mut pixels_ctx,
        |pixels, seg: StripAlphaFillSegment| {
            let base = seg.alpha_idx as usize;
            let x0 = usize::from(seg.fill.x0());
            let x1 = usize::from(seg.fill.x1());
            let y0 = usize::from(seg.fill.y());
            let cols = x1.saturating_sub(x0);
            for dx in 0..cols {
                let px = x0 + dx;
                if px >= wu {
                    break;
                }
                let col_off = base + dx * 4;
                if col_off + 4 > alphas.len() {
                    break;
                }
                for row in 0..4 {
                    let py = y0 + row;
                    if py >= hu {
                        break;
                    }
                    let cov = alphas[col_off + row];
                    if cov > 0 {
                        let idx = (oy + py) * stride + (ox + px);
                        pixels[idx] = cov;
                    }
                }
            }
        },
        |pixels, seg: StripFillSegment| {
            let x0 = usize::from(seg.x0()).min(wu);
            let x1 = usize::from(seg.x1()).min(wu);
            let y0 = usize::from(seg.y()).min(hu);
            let y1 = (usize::from(seg.y()) + 4).min(hu);
            for py in y0..y1 {
                let row_start = (oy + py) * stride + ox;
                pixels[row_start + x0..row_start + x1].fill(255);
            }
        },
    );
}

const MAX_HINT_CACHE_ENTRIES: usize = 16;

const HINTING_OPTIONS: HintingOptions = HintingOptions {
    engine: Engine::AutoFallback,
    target: Target::Smooth {
        mode: SmoothMode::Lcd,
        symmetric_rendering: false,
        preserve_linear_metrics: true,
    },
};

struct BezPathPen<'a>(&'a mut BezPath);

impl OutlinePen for BezPathPen<'_> {
    #[inline]
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), f64::from(y)));
    }

    #[inline]
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), f64::from(y)));
    }

    #[inline]
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.curve_to(
            (f64::from(cx0), f64::from(cy0)),
            (f64::from(cx1), f64::from(cy1)),
            (f64::from(x), f64::from(y)),
        );
    }

    #[inline]
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0
            .quad_to((f64::from(cx), f64::from(cy)), (f64::from(x), f64::from(y)));
    }

    #[inline]
    fn close(&mut self) {
        self.0.close_path();
    }
}

/// 单源单色字形轮廓提取（支持垂直提示缓存、`FontEmbolden` 扩张与合成倾斜），供
/// `SdfMaskAtlas` 与 `SlugTextCache` 共同消费，消除双份轮廓提取逻辑。
#[allow(clippy::too_many_arguments)]
pub(super) fn extract_monochrome_outline_raw<K: PartialEq>(
    font: &parley::FontData,
    glyph_id: u32,
    norm_size: f32,
    hint_key: Option<K>,
    norm_skew: f32,
    embolden_amt: f32,
    normalized_coords: &[i16],
    hint_cache: &mut Vec<(K, HintingInstance)>,
    out_path: &mut BezPath,
) -> Result<bool, ()> {
    let font_ref = FontRef::from_index(font.data.data(), font.index).map_err(|_| ())?;
    let outlines = font_ref.outline_glyphs();
    let outline = outlines.get(GlyphId::from(glyph_id)).ok_or(())?;

    let mut stack_coords = [NormalizedCoord::default(); 4];
    let heap_coords: Vec<NormalizedCoord>;
    let skrifa_coords: &[NormalizedCoord] = if normalized_coords.len() <= 4 {
        for (i, &bits) in normalized_coords.iter().enumerate() {
            stack_coords[i] = NormalizedCoord::from_bits(bits);
        }
        &stack_coords[..normalized_coords.len()]
    } else {
        heap_coords = normalized_coords
            .iter()
            .map(|&bits| NormalizedCoord::from_bits(bits))
            .collect();
        &heap_coords
    };

    let mut unhinted_scale = 1.0_f64;
    out_path.truncate(0);
    let hinted_ok = if let Some(key) = hint_key {
        let hinter = if let Some(pos) = hint_cache.iter().position(|(k, _)| *k == key) {
            if pos + 1 != hint_cache.len() {
                let entry = hint_cache.remove(pos);
                hint_cache.push(entry);
            }
            hint_cache.last().map(|(_, h)| h)
        } else if let Ok(h) = HintingInstance::new(
            &outlines,
            Size::new(norm_size),
            LocationRef::new(skrifa_coords),
            HINTING_OPTIONS,
        ) {
            if hint_cache.len() >= MAX_HINT_CACHE_ENTRIES {
                hint_cache.remove(0);
            }
            hint_cache.push((key, h));
            hint_cache.last().map(|(_, h)| h)
        } else {
            None
        };
        hinter.is_some_and(|h| {
            outline
                .draw(DrawSettings::hinted(h, false), &mut BezPathPen(out_path))
                .is_ok()
        })
    } else {
        false
    };
    let draw_ok = if hinted_ok {
        true
    } else {
        out_path.truncate(0);
        let upem = f32::from(font_ref.head().map_err(|_| ())?.units_per_em());
        if !(upem.is_finite() && upem > 0.0) {
            return Err(());
        }
        unhinted_scale = f64::from(norm_size / upem);
        outline
            .draw(
                DrawSettings::unhinted(Size::new(upem), LocationRef::new(skrifa_coords)),
                &mut BezPathPen(out_path),
            )
            .is_ok()
    };
    if !draw_ok {
        return Err(());
    }
    if out_path.elements().is_empty() {
        return Ok(false);
    }

    let scale_flip = Affine::scale_non_uniform(unhinted_scale, -unhinted_scale);
    out_path.apply_affine(scale_flip);

    if embolden_amt > 0.0 {
        let amt = f64::from(embolden_amt);
        *out_path = expand_path(&*out_path, Diagonal2::new(amt, amt), Join::Miter, 4.0, 0.1);
    }
    if norm_skew != 0.0 {
        out_path.apply_affine(Affine::skew(-f64::from(norm_skew), 0.0));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vello_common::fearless_simd::Level;

    #[test]
    fn tofu_and_lcd_spatial_tiles_preserve_guard_rings_and_subpixel_asymmetry() {
        let mut strip_gen = StripGenerator::new(64, 64, Level::new());
        let mut strip_storage = StripStorage::default();
        let tofu = rasterize_tofu_mask_tile(18, 22, 1.5, &mut strip_gen, &mut strip_storage);
        let pw = 20usize;
        assert_eq!(tofu.len(), pw * 24);
        assert!(tofu.iter().any(|&v| v > 200), "tofu must emit visible ink");
        for x in 0..pw {
            assert_eq!(tofu[x], 0, "top guard row must remain zero");
            assert_eq!(tofu[23 * pw + x], 0, "bottom guard row must remain zero");
        }

        // 仅覆盖左半像素 `[0.0..0.33]` 的竖条，验证空间 LCD 覆盖率满足 `left > right` 且保留物理左->右序。
        let mut thin = BezPath::new();
        thin.extend(Rect::new(2.0, 1.0, 2.34, 8.0).path_elements(0.1));
        let lcd =
            rasterize_lcd_spatial_tile(&thin, 0, 0, 8, 10, 0.0, &mut strip_gen, &mut strip_storage)
                .expect("lcd tile");
        let lpw = 10usize;
        let off = (5 * lpw + 3) * 4;
        let (left_cov, _center_cov, right_cov, alpha) =
            (lcd[off], lcd[off + 1], lcd[off + 2], lcd[off + 3]);
        assert_eq!(alpha, 255);
        assert!(
            left_cov > right_cov && left_cov > 100,
            "left-aligned 1/3px stem must weight left subpixel > right, got ({left_cov}, {right_cov})"
        );
    }
}
