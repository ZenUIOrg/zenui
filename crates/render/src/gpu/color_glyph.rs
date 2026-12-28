//! 原生彩色字形（`CBDT`/`CBLC`/`sbix` PNG 与 `COLRv0`/`COLRv1`）、缺字豆腐块与空间 LCD
//! 亚像素覆盖率光栅化器（`#![forbid(unsafe_code)]`）。
//!
//! 所有光栅化结果均产出紧凑的 `(w + 2) × (h + 2)` 瓦片字节（自带四周 1px 透明保护环），
//! 直接上传至 [`super::atlas_pool::ShelfLruAtlasPool`]，绝不维护全图集 CPU 镜像。

use std::io::Cursor;

use skrifa::bitmap::{BitmapData, BitmapFormat, BitmapGlyph, Origin};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{
    DrawSettings, Engine, HintingInstance, HintingOptions, OutlinePen, SmoothMode, Target,
};
use skrifa::raw::TableProvider;
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider};
use vello_common::geometry::RectU16;
use vello_common::kurbo::{
    Affine, BezPath, Cap, Diagonal2, Join, Rect, Shape, Stroke, expand_path,
};
use vello_common::peniko::Fill;
use vello_common::strip::{StripAlphaFillSegment, StripFillSegment, visit_strip_fill_segments};
use vello_common::strip_generator::{StripGenerator, StripStorage};

use super::atlas_pool::MAX_TILE_DIM;

#[path = "colr_painter.rs"]
mod colr_painter;

pub(super) use colr_painter::{ColrRasterOutcome, try_rasterize_colr_glyph};

/// 与 `text::color` 保持同源的 PNG 位图字形图集字号上限（超过时按契约发射替换标记并计入 `glyph_fallbacks`）。
pub(super) const BITMAP_ATLAS_MAX_PPEM: f32 = 128.0;
/// 单张 PNG 位图最大解码边长（防止损坏/恶意 PNG 炸弹触发巨额堆分配）。
const MAX_DECODED_PNG_DIM: u32 = 1024;

/// 已光栅化且含四周 1px 透明保护环的预乘 `Rgba8Unorm` 彩色瓦片。
pub(super) struct RasterizedColorTile {
    pub(super) content_w: u16,
    pub(super) content_h: u16,
    /// 目标绘制盒相对字形基线原点的物理像素坐标 `[x0, y0, x1, y1]`（允许非 1:1 缩放，如 `CBDT`/`sbix`）。
    pub(super) dest_rel_bounds: [f32; 4],
    /// 是否需要双线性采样（位图缩放或含合成斜切时为 `true`，1:1 整数对齐时为 `false`）。
    pub(super) use_linear: bool,
    /// 紧凑预乘 RGBA8 字节，长度恒等于 `(content_w + 2) * (content_h + 2) * 4`。
    pub(super) padded_rgba: Vec<u8>,
}

/// 位图字形解码结果分类。
pub(super) enum BitmapGlyphOutcome {
    /// 字体该字形无位图 strike，可继续尝试轮廓。
    None,
    /// 解码成功，产出带 1px 保护环的预乘 RGBA8 瓦片。
    Decoded(RasterizedColorTile),
    /// 命中 PNG 位图但物理字号超过 `BITMAP_ATLAS_MAX_PPEM`，须发射确定性豆腐块并计入 `glyph_fallbacks`。
    OversizedNeedsTofu,
    /// 原始 BGRA / 掩码位图、损坏 PNG 或异常字体度量：按契约先尝试单色轮廓，无可见轮廓时发射豆腐块。
    UnsupportedOrCorrupt,
}

/// 尝试将 `CBDT`/`CBLC`/`sbix` 位图字形解码为带 1px 透明保护环的预乘 RGBA8 瓦片。
pub(super) fn try_decode_bitmap_glyph(
    font_ref: &FontRef<'_>,
    glyph_id: u32,
    phys_size: f32,
) -> BitmapGlyphOutcome {
    let strikes = font_ref.bitmap_strikes();
    let Some(bitmap_glyph) = strikes.glyph_for_size(Size::new(phys_size), GlyphId::from(glyph_id))
    else {
        return BitmapGlyphOutcome::None;
    };
    let BitmapData::Png(png_bytes) = bitmap_glyph.data else {
        return BitmapGlyphOutcome::UnsupportedOrCorrupt;
    };
    if phys_size > BITMAP_ATLAS_MAX_PPEM {
        return BitmapGlyphOutcome::OversizedNeedsTofu;
    }
    let Some((raw_w, raw_h, raw_premul)) = decode_png_premul_rgba8(png_bytes) else {
        return BitmapGlyphOutcome::UnsupportedOrCorrupt;
    };
    if raw_w == 0 || raw_h == 0 {
        return BitmapGlyphOutcome::None;
    }

    // 超出单瓦片尺寸上限时做高质量盒式降采样以保证始终可入彩色图集；极端尺寸则交上层处理。
    let (content_w, content_h, src_rgba) =
        if raw_w > u32::from(MAX_TILE_DIM) || raw_h > u32::from(MAX_TILE_DIM) {
            let max_d = f32::from(MAX_TILE_DIM);
            let s = (max_d / raw_w as f32).min(max_d / raw_h as f32);
            let tw = ((raw_w as f32 * s).round() as u32).clamp(1, u32::from(MAX_TILE_DIM));
            let th = ((raw_h as f32 * s).round() as u32).clamp(1, u32::from(MAX_TILE_DIM));
            let down = box_downsample_premul_rgba8(&raw_premul, raw_w, raw_h, tw, th);
            (tw as u16, th as u16, down)
        } else {
            (raw_w as u16, raw_h as u16, raw_premul)
        };

    let Ok(head) = font_ref.head() else {
        return BitmapGlyphOutcome::UnsupportedOrCorrupt;
    };
    let upem = f32::from(head.units_per_em());
    if !(upem.is_finite() && upem > 0.0) {
        return BitmapGlyphOutcome::UnsupportedOrCorrupt;
    }

    let is_apple_color_emoji = strikes.format() == Some(BitmapFormat::Sbix)
        && font_ref
            .localized_strings(StringId::POSTSCRIPT_NAME)
            .any(|name| name.chars().eq("AppleColorEmoji".chars()));

    let Some(dest_rel_bounds) = compute_bitmap_dest_bounds(
        &bitmap_glyph,
        raw_w,
        raw_h,
        phys_size,
        upem,
        is_apple_color_emoji,
    ) else {
        return BitmapGlyphOutcome::UnsupportedOrCorrupt;
    };

    let dest_w = dest_rel_bounds[2] - dest_rel_bounds[0];
    let dest_h = dest_rel_bounds[3] - dest_rel_bounds[1];
    let use_linear = (dest_w - f32::from(content_w)).abs() > 1e-3
        || (dest_h - f32::from(content_h)).abs() > 1e-3
        || (dest_rel_bounds[0] - dest_rel_bounds[0].round()).abs() > 1e-3
        || (dest_rel_bounds[1] - dest_rel_bounds[1].round()).abs() > 1e-3;

    let padded_rgba = pack_padded_rgba8(&src_rgba, content_w, content_h);
    BitmapGlyphOutcome::Decoded(RasterizedColorTile {
        content_w,
        content_h,
        dest_rel_bounds,
        use_linear,
        padded_rgba,
    })
}

/// 按与 `glifo 0.5.0` `calculate_bitmap_transform` 完全一致的几何变换计算位图相对基线的物理像素框。
fn compute_bitmap_dest_bounds(
    bitmap: &BitmapGlyph<'_>,
    raw_w: u32,
    raw_h: u32,
    phys_size: f32,
    upem: f32,
    is_apple_color_emoji: bool,
) -> Option<[f32; 4]> {
    if !(bitmap.ppem_x.is_finite()
        && bitmap.ppem_y.is_finite()
        && bitmap.ppem_x > 0.0
        && bitmap.ppem_y > 0.0)
    {
        return None;
    }
    let sx = f64::from(phys_size / bitmap.ppem_x);
    let sy = f64::from(phys_size / bitmap.ppem_y);
    let font_units_to_size = f64::from(phys_size / upem);

    let (outer_x, outer_y) = if is_apple_color_emoji {
        (0.0, f64::from(phys_size) / 8.0)
    } else {
        (
            f64::from(bitmap.bearing_x) * font_units_to_size,
            -f64::from(bitmap.bearing_y) * font_units_to_size,
        )
    };

    let origin_shift_y = match bitmap.placement_origin {
        Origin::TopLeft => 0.0,
        Origin::BottomLeft => -f64::from(raw_h),
    };

    let x0 = outer_x + sx * f64::from(bitmap.inner_bearing_x);
    let y0 = outer_y + sy * (-f64::from(bitmap.inner_bearing_y) + origin_shift_y);
    let x1 = x0 + sx * f64::from(raw_w);
    let y1 = y0 + sy * f64::from(raw_h);
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return None;
    }
    Some([x0 as f32, y0 as f32, x1 as f32, y1 as f32])
}

/// 将 PNG 字节解码为行紧凑预乘 RGBA8（自动展开调色板/灰度/RGB/`tRNS` 并将 16-bit 降至 8-bit）。
fn decode_png_premul_rgba8(png_bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.width == 0
        || info.height == 0
        || info.width > MAX_DECODED_PNG_DIM
        || info.height > MAX_DECODED_PNG_DIM
    {
        return None;
    }
    let out_len = reader.output_buffer_size()?;
    let mut buf = vec![0_u8; out_len];
    let frame = reader.next_frame(&mut buf).ok()?;
    let w = frame.width;
    let h = frame.height;
    if frame.bit_depth != png::BitDepth::Eight
        || w == 0
        || h == 0
        || w > MAX_DECODED_PNG_DIM
        || h > MAX_DECODED_PNG_DIM
    {
        return None;
    }
    let src = &buf[..frame.buffer_size()];
    let pixel_count = (w as usize).checked_mul(h as usize)?;
    let mut rgba = vec![0_u8; pixel_count.checked_mul(4)?];

    match frame.color_type {
        png::ColorType::Rgba => {
            if src.len() < pixel_count * 4 {
                return None;
            }
            for i in 0..pixel_count {
                let s = i * 4;
                let a = src[s + 3];
                rgba[s] = premul_u8(src[s], a);
                rgba[s + 1] = premul_u8(src[s + 1], a);
                rgba[s + 2] = premul_u8(src[s + 2], a);
                rgba[s + 3] = a;
            }
        }
        png::ColorType::Rgb => {
            if src.len() < pixel_count * 3 {
                return None;
            }
            for i in 0..pixel_count {
                let s = i * 3;
                let d = i * 4;
                rgba[d] = src[s];
                rgba[d + 1] = src[s + 1];
                rgba[d + 2] = src[s + 2];
                rgba[d + 3] = 255;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            if src.len() < pixel_count * 2 {
                return None;
            }
            for i in 0..pixel_count {
                let g = src[i * 2];
                let a = src[i * 2 + 1];
                let pm = premul_u8(g, a);
                let d = i * 4;
                rgba[d] = pm;
                rgba[d + 1] = pm;
                rgba[d + 2] = pm;
                rgba[d + 3] = a;
            }
        }
        png::ColorType::Grayscale => {
            if src.len() < pixel_count {
                return None;
            }
            for (i, &g) in src.iter().enumerate().take(pixel_count) {
                let d = i * 4;
                rgba[d] = g;
                rgba[d + 1] = g;
                rgba[d + 2] = g;
                rgba[d + 3] = 255;
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some((w, h, rgba))
}

fn box_downsample_premul_rgba8(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let mut dst = vec![0_u8; (dst_w * dst_h * 4) as usize];
    for dy in 0..dst_h {
        let sy0 = (u64::from(dy) * u64::from(src_h) / u64::from(dst_h)) as u32;
        let sy1 = ((u64::from(dy + 1) * u64::from(src_h)).div_ceil(u64::from(dst_h)) as u32)
            .clamp(sy0 + 1, src_h);
        for dx in 0..dst_w {
            let sx0 = (u64::from(dx) * u64::from(src_w) / u64::from(dst_w)) as u32;
            let sx1 = ((u64::from(dx + 1) * u64::from(src_w)).div_ceil(u64::from(dst_w)) as u32)
                .clamp(sx0 + 1, src_w);
            let mut sum = [0_u32; 4];
            let mut count = 0_u32;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let off = ((sy * src_w + sx) * 4) as usize;
                    for c in 0..4 {
                        sum[c] += u32::from(src[off + c]);
                    }
                    count += 1;
                }
            }
            let doff = ((dy * dst_w + dx) * 4) as usize;
            let half = count / 2;
            for c in 0..4 {
                dst[doff + c] = ((sum[c] + half) / count).min(255) as u8;
            }
        }
    }
    dst
}

fn pack_padded_rgba8(src: &[u8], w: u16, h: u16) -> Vec<u8> {
    let pw = usize::from(w) + 2;
    let ph = usize::from(h) + 2;
    let mut padded = vec![0_u8; pw * ph * 4];
    let row_bytes = usize::from(w) * 4;
    for row in 0..usize::from(h) {
        let src_off = row * row_bytes;
        let dst_off = ((row + 1) * pw + 1) * 4;
        padded[dst_off..dst_off + row_bytes].copy_from_slice(&src[src_off..src_off + row_bytes]);
    }
    padded
}

#[inline]
fn premul_u8(c: u8, a: u8) -> u8 {
    ((u32::from(c) * u32::from(a) + 127) / 255) as u8
}

// ============================================================================
// 确定性缺字豆腐块（Tofu）与空间 LCD `(left, center, right)` 光栅化器
// ============================================================================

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

fn blit_strips_u8(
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
/// `SdfMaskAtlas` 与 `NativeGpuPaintSink` 共同消费，消除双份轮廓提取逻辑。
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
    fn colr_v0_fixture_rasterizes_red_green_and_blended_blue_strip() {
        let font_ref = FontRef::from_index(zenui_test_support::COLOR_EMOJI_COLR, 0).expect("colr");
        let gid = font_ref
            .charmap()
            .map('\u{1F600}')
            .expect("emoji gid")
            .to_u32();
        let mut strip_gen = StripGenerator::new(64, 64, Level::new());
        let mut strip_storage = StripStorage::default();
        let ColrRasterOutcome::Rendered(tile) = try_rasterize_colr_glyph(
            &font_ref,
            gid,
            64.0,
            0.0,
            &[],
            [0, 0, 0, 255],
            &mut strip_gen,
            &mut strip_storage,
        ) else {
            panic!("expected COLR tile");
        };
        let pw = usize::from(tile.content_w) + 2;
        let sample = |x: usize, y: usize| -> [u8; 4] {
            let off = ((y + 1) * pw + (x + 1)) * 4;
            [
                tile.padded_rgba[off],
                tile.padded_rgba[off + 1],
                tile.padded_rgba[off + 2],
                tile.padded_rgba[off + 3],
            ]
        };
        let cy = usize::from(tile.content_h) / 2;
        let left = sample(usize::from(tile.content_w) / 4, cy);
        let right = sample(usize::from(tile.content_w) * 3 / 4, cy);
        let mid_left = sample(usize::from(tile.content_w) * 45 / 100, cy);
        assert_eq!(left, [255, 0, 0, 255], "left half must be solid red");
        assert_eq!(right, [0, 255, 0, 255], "right half must be solid green");
        assert!(
            mid_left[0] > 100 && mid_left[2] > 100 && mid_left[1] < 20 && mid_left[3] == 255,
            "50% blue vertical strip must blend over red half, got {mid_left:?}"
        );
        // 确认外围 1px 保护环全透明。
        for x in 0..pw {
            assert_eq!(&tile.padded_rgba[x * 4..x * 4 + 4], &[0, 0, 0, 0]);
        }
    }

    #[test]
    fn cbdt_fixture_decodes_png_strike_and_enforces_128_ppem_limit() {
        let font_ref = FontRef::from_index(zenui_test_support::COLOR_EMOJI_CBDT, 0).expect("cbdt");
        let gid = font_ref
            .charmap()
            .map('\u{1F600}')
            .expect("emoji gid")
            .to_u32();
        let BitmapGlyphOutcome::Decoded(tile) = try_decode_bitmap_glyph(&font_ref, gid, 32.0)
        else {
            panic!("expected decoded CBDT tile");
        };
        assert_eq!((tile.content_w, tile.content_h), (32, 32));
        let pw = usize::from(tile.content_w) + 2;
        let sample = |x: usize, y: usize| -> [u8; 4] {
            let off = ((y + 1) * pw + (x + 1)) * 4;
            [
                tile.padded_rgba[off],
                tile.padded_rgba[off + 1],
                tile.padded_rgba[off + 2],
                tile.padded_rgba[off + 3],
            ]
        };
        assert_eq!(sample(4, 16), [255, 0, 0, 255]);
        assert_eq!(sample(28, 16), [0, 255, 0, 255]);
        assert_eq!(sample(16, 16), [255, 255, 0, 255]);

        assert!(
            matches!(
                try_decode_bitmap_glyph(&font_ref, gid, 150.0),
                BitmapGlyphOutcome::OversizedNeedsTofu
            ),
            "PNG strikes > 128 ppem must trigger explicit tofu fallback"
        );
    }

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
