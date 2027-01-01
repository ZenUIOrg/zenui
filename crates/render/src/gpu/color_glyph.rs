//! 原生彩色字形（`CBDT`/`CBLC`/`sbix` PNG 与 `COLRv0`/`COLRv1`）光栅化器（`#![forbid(unsafe_code)]`）。
//!
//! 所有光栅化结果均产出紧凑的 `(w + 2) × (h + 2)` 瓦片字节（自带四周 1px 透明保护环），
//! 直接上传至 [`super::atlas_pool::ShelfLruAtlasPool`]，绝不维护全图集 CPU 镜像。

#[cfg(feature = "bitmap-glyphs")]
use std::io::Cursor;

#[cfg(feature = "bitmap-glyphs")]
use skrifa::bitmap::{BitmapData, BitmapFormat, BitmapGlyph, Origin};
use skrifa::instance::Size;
#[cfg(feature = "bitmap-glyphs")]
use skrifa::raw::TableProvider;
#[cfg(feature = "bitmap-glyphs")]
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider};

#[cfg(feature = "bitmap-glyphs")]
use super::atlas_pool::MAX_TILE_DIM;

#[path = "colr_painter.rs"]
mod colr_painter;

pub(super) use colr_painter::{ColrRasterOutcome, try_rasterize_colr_glyph};

/// 与 `text::color` 保持同源的 PNG 位图字形图集字号上限（超过时按契约发射替换标记并计入 `glyph_fallbacks`）。
#[cfg(feature = "bitmap-glyphs")]
pub(super) const BITMAP_ATLAS_MAX_PPEM: f32 = 128.0;
/// 单张 PNG 位图最大解码边长（防止损坏/恶意 PNG 炸弹触发巨额堆分配）。
#[cfg(feature = "bitmap-glyphs")]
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
#[cfg_attr(not(feature = "bitmap-glyphs"), allow(dead_code))]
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
    #[cfg(not(feature = "bitmap-glyphs"))]
    {
        let _ = bitmap_glyph.data;
        BitmapGlyphOutcome::UnsupportedOrCorrupt
    }
    #[cfg(feature = "bitmap-glyphs")]
    {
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
}

/// 按与 `glifo 0.5.0` `calculate_bitmap_transform` 完全一致的几何变换计算位图相对基线的物理像素框。
#[cfg(feature = "bitmap-glyphs")]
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
#[cfg(feature = "bitmap-glyphs")]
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

#[cfg(feature = "bitmap-glyphs")]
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

#[cfg(test)]
mod tests {
    use super::*;
    use vello_common::fearless_simd::Level;
    use vello_common::strip_generator::{StripGenerator, StripStorage};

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

    #[cfg(feature = "bitmap-glyphs")]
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
}
