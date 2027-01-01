//! 原生彩色字形（`CBDT`/`CBLC`/`sbix` PNG 与 `COLRv0`/`COLRv1`）光栅化器（`#![forbid(unsafe_code)]`）。
//!
//! 所有光栅化结果均产出紧凑的 `(w + 2) × (h + 2)` 瓦片字节（自带四周 1px 透明保护环），
//! 直接上传至 [`super::atlas_pool::ShelfLruAtlasPool`]，绝不维护全图集 CPU 镜像。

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

/// `iCCP`/`zTXt` 元数据块解压上限（`IDAT` 像素流由 `zune-png` 按 `row_size * height` 独立限额）。
#[cfg(feature = "bitmap-glyphs")]
const MAX_PNG_METADATA_INFLATE_BYTES: usize = 256 * 1024;

#[cfg(feature = "bitmap-glyphs")]
fn png_crc32(chunk_type: &[u8], payload: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in chunk_type.iter().chain(payload.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(feature = "bitmap-glyphs")]
struct PngChunkSummary {
    pre_idat_ztxt: u8,
    pre_idat_iccp: u8,
}

/// 严格校验 PNG 签名、逐块边界与 CRC-32、首块 `IHDR`、至少一个 `IDAT` 以及显式 `IEND` 终止块，
/// 并限制压缩元数据块数量防止多块串联放大。
///
/// 原因：`zune-png` 流式解码器在未见 `IEND` 就遇 EOF 时会以零填充行返回 `Ok`，且跳过 `IDAT` CRC；
/// 前置校验可闭默认拒收截断/损坏字形，让调用方诚实回退轮廓或替换标记。
#[cfg(feature = "bitmap-glyphs")]
fn validate_png_chunks(png_bytes: &[u8]) -> Option<PngChunkSummary> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    const MAX_ZTXT_CHUNKS: u8 = 4;
    const MAX_ICCP_CHUNKS: u8 = 1;
    if png_bytes.get(..8)? != PNG_SIG {
        return None;
    }
    let mut pos = 8_usize;
    let mut chunk_index = 0_usize;
    let mut saw_idat = false;
    let mut total_ztxt = 0_u8;
    let mut total_iccp = 0_u8;
    let mut pre_idat_ztxt = 0_u8;
    let mut pre_idat_iccp = 0_u8;
    while pos < png_bytes.len() {
        let len_end = pos.checked_add(4)?;
        let type_end = len_end.checked_add(4)?;
        let len = u32::from_be_bytes(png_bytes.get(pos..len_end)?.try_into().ok()?) as usize;
        let kind = png_bytes.get(len_end..type_end)?;
        let payload_end = type_end.checked_add(len)?;
        let crc_end = payload_end.checked_add(4)?;
        let payload = png_bytes.get(type_end..payload_end)?;
        let expected_crc =
            u32::from_be_bytes(png_bytes.get(payload_end..crc_end)?.try_into().ok()?);
        if png_crc32(kind, payload) != expected_crc {
            return None;
        }
        if chunk_index == 0 && (kind != b"IHDR" || len != 13) {
            return None;
        }
        if kind == b"IDAT" {
            saw_idat = true;
        } else if kind == b"zTXt" {
            total_ztxt = total_ztxt.checked_add(1)?;
            if total_ztxt > MAX_ZTXT_CHUNKS {
                return None;
            }
            if !saw_idat {
                pre_idat_ztxt += 1;
            }
        } else if kind == b"iCCP" {
            total_iccp = total_iccp.checked_add(1)?;
            if total_iccp > MAX_ICCP_CHUNKS {
                return None;
            }
            if !saw_idat {
                pre_idat_iccp += 1;
            }
        }
        if kind == b"IEND" {
            return (len == 0 && saw_idat).then_some(PngChunkSummary {
                pre_idat_ztxt,
                pre_idat_iccp,
            });
        }
        pos = crc_end;
        chunk_index += 1;
    }
    None
}

/// 将 PNG 字节解码为行紧凑预乘 RGBA8（自动展开调色板/灰度/RGB/`tRNS`/Adam7 并将 16-bit 降至 8-bit）。
#[cfg(feature = "bitmap-glyphs")]
fn decode_png_premul_rgba8(png_bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    use zune_png::PngDecoder;
    use zune_png::zune_core::bytestream::ZCursor;
    use zune_png::zune_core::colorspace::ColorSpace;
    use zune_png::zune_core::options::DecoderOptions;

    let summary = validate_png_chunks(png_bytes)?;

    let options = DecoderOptions::default()
        .png_set_strip_to_8bit(true)
        .png_set_add_alpha_channel(true)
        .png_set_confirm_crc(true)
        .inflate_set_confirm_adler(true)
        .inflate_set_limit(MAX_PNG_METADATA_INFLATE_BYTES)
        .set_max_width(MAX_DECODED_PNG_DIM as usize)
        .set_max_height(MAX_DECODED_PNG_DIM as usize);
    let mut decoder = PngDecoder::new_with_options(ZCursor::new(png_bytes), options);
    decoder.decode_headers().ok()?;
    // `zune-png` 在 `iCCP`/`zTXt` 解压触及 `inflate_set_limit` 或损坏时仅记警告而不返回 `Err`；
    // 核对解析数量确保超限/损坏元数据闭默认拒收而非静默放行。
    if summary.pre_idat_ztxt > 0
        && decoder
            .info()
            .is_none_or(|info| info.ztxt_chunk.len() != usize::from(summary.pre_idat_ztxt))
    {
        return None;
    }
    if summary.pre_idat_iccp > 0 && decoder.info().is_none_or(|info| info.icc_profile.is_none()) {
        return None;
    }
    let (w_usize, h_usize) = decoder.dimensions()?;
    let w = u32::try_from(w_usize).ok()?;
    let h = u32::try_from(h_usize).ok()?;
    if w == 0 || h == 0 || w > MAX_DECODED_PNG_DIM || h > MAX_DECODED_PNG_DIM {
        return None;
    }
    let colorspace = decoder.colorspace()?;
    let src = decoder.decode_raw().ok()?;
    let pixel_count = w_usize.checked_mul(h_usize)?;
    let mut rgba = vec![0_u8; pixel_count.checked_mul(4)?];

    match colorspace {
        ColorSpace::RGBA => {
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
        ColorSpace::LumaA => {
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
        _ => return None,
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

    #[cfg(feature = "bitmap-glyphs")]
    #[test]
    fn zune_png_decodes_16bit_palette_trns_luma_adam7_and_rejects_oversized() {
        use zune_png::PngEncoder;
        use zune_png::zune_core::bit_depth::BitDepth;
        use zune_png::zune_core::colorspace::ColorSpace;
        use zune_png::zune_core::options::EncoderOptions;

        fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(data);
            let mut crc = 0xFFFF_FFFF_u32;
            for &b in kind.iter().chain(data.iter()) {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            out.extend_from_slice(&(!crc).to_be_bytes());
        }

        fn zlib_stored(bytes: &[u8]) -> Vec<u8> {
            let (mut a, mut b) = (1_u32, 0_u32);
            for &byte in bytes {
                a = (a + u32::from(byte)) % 65_521;
                b = (b + a) % 65_521;
            }
            let mut out = vec![0x78, 0x01];
            let chunks: Vec<&[u8]> = if bytes.is_empty() {
                vec![&[][..]]
            } else {
                bytes.chunks(65_535).collect()
            };
            for (idx, chunk) in chunks.iter().enumerate() {
                let is_last = u8::from(idx + 1 == chunks.len());
                out.push(is_last);
                let len = chunk.len() as u16;
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&(!len).to_le_bytes());
                out.extend_from_slice(chunk);
            }
            out.extend_from_slice(&((b << 16) | a).to_be_bytes());
            out
        }

        // 1. 16-bit RGBA (big-endian): [0xFF00, 0x0000, 0x8000, 0x8000] -> stripped 8-bit [255, 0, 128, 128] -> premul [128, 0, 64, 128].
        let px16: [u8; 8] = [0xFF, 0x00, 0x00, 0x00, 0x80, 0x00, 0x80, 0x00];
        let mut png16 = Vec::new();
        PngEncoder::new(
            &px16,
            EncoderOptions::new(1, 1, ColorSpace::RGBA, BitDepth::Sixteen),
        )
        .encode(&mut png16)
        .expect("encode 16-bit rgba");
        let (w, h, rgba16) = decode_png_premul_rgba8(&png16).expect("decode 16-bit");
        assert_eq!((w, h), (1, 1));
        assert_eq!(rgba16, vec![128, 0, 64, 128]);

        // 2. Indexed palette + tRNS (2x1): idx 0 = red @ alpha 128, idx 1 = green @ default alpha 255.
        let mut pal = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(&mut pal, b"IHDR", &[0, 0, 0, 2, 0, 0, 0, 1, 8, 3, 0, 0, 0]);
        png_chunk(&mut pal, b"PLTE", &[255, 0, 0, 0, 255, 0]);
        png_chunk(&mut pal, b"tRNS", &[128]);
        png_chunk(&mut pal, b"IDAT", &zlib_stored(&[0, 0, 1]));
        png_chunk(&mut pal, b"IEND", &[]);
        let (w, h, pal_rgba) = decode_png_premul_rgba8(&pal).expect("decode palette+tRNS");
        assert_eq!((w, h), (2, 1));
        assert_eq!(pal_rgba, vec![128, 0, 0, 128, 0, 255, 0, 255]);

        // 3. Grayscale + alpha (1x1): gray=200, alpha=128 -> premul [100, 100, 100, 128].
        let mut gray = Vec::new();
        PngEncoder::new(
            &[200_u8, 128_u8],
            EncoderOptions::new(1, 1, ColorSpace::LumaA, BitDepth::Eight),
        )
        .encode(&mut gray)
        .expect("encode lumaA");
        let (_, _, gray_rgba) = decode_png_premul_rgba8(&gray).expect("decode lumaA");
        assert_eq!(gray_rgba, vec![100, 100, 100, 128]);

        // 4. Adam7 interlaced 2x2 RGB:
        //    Pass 1: (0,0); Pass 2-5 empty for 2x2; Pass 6: (1,0); Pass 7: (0,1), (1,1).
        let mut adam7 = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut adam7,
            b"IHDR",
            &[0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 1],
        );
        let raw_a7 = [
            0, 10, 20, 30, // pass 1: (0, 0)
            0, 40, 50, 60, // pass 6: (1, 0)
            0, 70, 80, 90, 100, 110, 120, // pass 7: (0, 1), (1, 1)
        ];
        png_chunk(&mut adam7, b"IDAT", &zlib_stored(&raw_a7));
        png_chunk(&mut adam7, b"IEND", &[]);
        let (w, h, a7_rgba) = decode_png_premul_rgba8(&adam7).expect("decode adam7");
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            a7_rgba,
            vec![
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255
            ]
        );

        // 5. Oversized (> MAX_DECODED_PNG_DIM = 1024) header-only bomb rejected before body decode.
        let mut bomb = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&(MAX_DECODED_PNG_DIM + 1).to_be_bytes());
        ihdr.extend_from_slice(&1_u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        png_chunk(&mut bomb, b"IHDR", &ihdr);
        png_chunk(&mut bomb, b"IDAT", &zlib_stored(&[0, 0, 0, 0, 0]));
        png_chunk(&mut bomb, b"IEND", &[]);
        assert!(decode_png_premul_rgba8(&bomb).is_none());

        // 6. 8-bit Luma (no alpha), Palette (no tRNS), and RGB + tRNS.
        let mut luma = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(&mut luma, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]);
        png_chunk(&mut luma, b"IDAT", &zlib_stored(&[0, 180]));
        png_chunk(&mut luma, b"IEND", &[]);
        let (_, _, luma_rgba) = decode_png_premul_rgba8(&luma).expect("decode 8-bit luma");
        assert_eq!(luma_rgba, vec![180, 180, 180, 255]);

        let mut pal_opaque = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut pal_opaque,
            b"IHDR",
            &[0, 0, 0, 1, 0, 0, 0, 1, 8, 3, 0, 0, 0],
        );
        png_chunk(&mut pal_opaque, b"PLTE", &[12, 34, 56]);
        png_chunk(&mut pal_opaque, b"IDAT", &zlib_stored(&[0, 0]));
        png_chunk(&mut pal_opaque, b"IEND", &[]);
        let (_, _, pal_opaque_rgba) =
            decode_png_premul_rgba8(&pal_opaque).expect("decode opaque palette");
        assert_eq!(pal_opaque_rgba, vec![12, 34, 56, 255]);

        let mut rgb_trns = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut rgb_trns,
            b"IHDR",
            &[0, 0, 0, 2, 0, 0, 0, 1, 8, 2, 0, 0, 0],
        );
        png_chunk(&mut rgb_trns, b"tRNS", &[0, 10, 0, 20, 0, 30]);
        png_chunk(
            &mut rgb_trns,
            b"IDAT",
            &zlib_stored(&[0, 10, 20, 30, 40, 50, 60]),
        );
        png_chunk(&mut rgb_trns, b"IEND", &[]);
        let (_, _, rgb_trns_rgba) = decode_png_premul_rgba8(&rgb_trns).expect("decode RGB+tRNS");
        assert_eq!(rgb_trns_rgba, vec![0, 0, 0, 0, 40, 50, 60, 255]);

        // 7. Truncated IDAT mid-chunk (missing IEND) must fail closed, never returning blank pixels.
        let mut valid16 = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut valid16,
            b"IHDR",
            &[0, 0, 0, 16, 0, 0, 0, 16, 8, 6, 0, 0, 0],
        );
        let mut raw16 = vec![0_u8; 16 * (16 * 4 + 1)];
        for row in 0..16 {
            let base = row * (16 * 4 + 1) + 1;
            for px in 0..16 {
                raw16[base + px * 4] = 255;
                raw16[base + px * 4 + 3] = 255;
            }
        }
        let z16 = zlib_stored(&raw16);
        png_chunk(&mut valid16, b"IDAT", &z16);
        png_chunk(&mut valid16, b"IEND", &[]);
        assert!(decode_png_premul_rgba8(&valid16).is_some());
        let trunc_mid_idat = &valid16[..50];
        assert!(decode_png_premul_rgba8(trunc_mid_idat).is_none());

        // 8. Complete chunk framing + IEND carrying a truncated zlib stream inside IDAT fails closed.
        let mut trunc_zlib = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut trunc_zlib,
            b"IHDR",
            &[0, 0, 0, 16, 0, 0, 0, 16, 8, 6, 0, 0, 0],
        );
        png_chunk(&mut trunc_zlib, b"IDAT", &z16[..12]);
        png_chunk(&mut trunc_zlib, b"IEND", &[]);
        assert!(decode_png_premul_rgba8(&trunc_zlib).is_none());

        // 9. Corrupted IDAT CRC fails closed.
        let mut bad_crc = valid16.clone();
        let iend_len = 12;
        let idat_crc_last = bad_crc.len() - iend_len - 1;
        bad_crc[idat_crc_last] ^= 0xFF;
        assert!(decode_png_premul_rgba8(&bad_crc).is_none());

        // 10. Small valid zTXt succeeds; oversized zTXt & iCCP (> MAX_PNG_METADATA_INFLATE_BYTES) fail closed.
        let mut ztxt_small = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut ztxt_small,
            b"IHDR",
            &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0],
        );
        let mut small_payload = b"note\0\x00".to_vec();
        small_payload.extend_from_slice(&zlib_stored(b"ok"));
        png_chunk(&mut ztxt_small, b"zTXt", &small_payload);
        png_chunk(&mut ztxt_small, b"IDAT", &zlib_stored(&[0, 255, 0, 0, 255]));
        png_chunk(&mut ztxt_small, b"IEND", &[]);
        assert_eq!(
            decode_png_premul_rgba8(&ztxt_small),
            Some((1, 1, vec![255, 0, 0, 255]))
        );

        let mut ztxt_bomb = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut ztxt_bomb,
            b"IHDR",
            &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0],
        );
        let mut ztxt_payload = b"bomb\0\x00".to_vec();
        ztxt_payload.extend_from_slice(&zlib_stored(&vec![
            0_u8;
            MAX_PNG_METADATA_INFLATE_BYTES + 4096
        ]));
        png_chunk(&mut ztxt_bomb, b"zTXt", &ztxt_payload);
        png_chunk(&mut ztxt_bomb, b"IDAT", &zlib_stored(&[0, 255, 0, 0, 255]));
        png_chunk(&mut ztxt_bomb, b"IEND", &[]);
        assert!(decode_png_premul_rgba8(&ztxt_bomb).is_none());

        let mut iccp_bomb = b"\x89PNG\r\n\x1a\n".to_vec();
        png_chunk(
            &mut iccp_bomb,
            b"IHDR",
            &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0],
        );
        let mut iccp_payload = b"icc\0\x00".to_vec();
        iccp_payload.extend_from_slice(&zlib_stored(&vec![
            0_u8;
            MAX_PNG_METADATA_INFLATE_BYTES + 4096
        ]));
        png_chunk(&mut iccp_bomb, b"iCCP", &iccp_payload);
        png_chunk(&mut iccp_bomb, b"IDAT", &zlib_stored(&[0, 255, 0, 0, 255]));
        png_chunk(&mut iccp_bomb, b"IEND", &[]);
        assert!(decode_png_premul_rgba8(&iccp_bomb).is_none());
    }
}
