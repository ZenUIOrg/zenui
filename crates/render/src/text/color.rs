//! 彩色字形格式识别。
//!
//! 识别只读 sfnt 表目录并检查表长非零，不解析字形数据；因此损坏的深层
//! 表仍交给 glifo/skrifa 处理，分类本身不会 panic。无法识别的容器按
//! [`ColorGlyphFormat::Monochrome`] 处理：单色轮廓是最后一种绘制方式，
//! 具体缺字形时由绘制层给出显式替换。

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

use parley::FontData;
use skrifa::bitmap::BitmapData;
use skrifa::instance::Size;
use skrifa::outline::OutlinePen;
use skrifa::{FontRef, GlyphId, MetadataProvider};

/// 一个字形 run 声明的彩色表示。
///
/// 分类来源是 run 实际使用的字体：应用资产或（opt-in 的）系统集合。格式
/// 决定绘制优先级——COLR 优先于位图，位图优先于轮廓——但永远不改变整形
/// 结果、caret、selection 或辅助功能文本偏移；它们只替换像素来源。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorGlyphFormat {
    /// 字体没有彩色或位图字形表；按文本色绘制轮廓。
    #[default]
    Monochrome,
    /// COLR/CPAL 分层彩色字形；glifo 按 COLR 绘制并忽略轮廓。
    Colr,
    /// CBDT/CBLC 或 sbix 位图字形；PNG 位图由渲染器解码，其余位图数据
    /// 回退到轮廓。
    Bitmap,
}

const COLOR_FORMAT_CACHE_LIMIT: usize = 4096;

/// 识别字体声明的彩色表示（按 `Blob::id() + face index` 缓存，避免逐 `TextRun` 重复扫描 sfnt 表目录）。
///
/// COLR 需要同时存在 CPAL 才算可着色；缺少调色板的容器按损坏处理并回退
/// 单色。位图只在 CBDT 与 CBLC 成对出现，或 sbix 存在时报告；单字形是否
/// 自带可绘制位图由绘制阶段逐字形决定。
pub(crate) fn classify(font: &FontData) -> ColorGlyphFormat {
    static CACHE: OnceLock<RwLock<HashMap<(u64, u32), ColorGlyphFormat>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    let key = (font.data.id(), font.index);
    if let Ok(guard) = cache.read()
        && let Some(&fmt) = guard.get(&key)
    {
        return fmt;
    }
    let fmt = classify_uncached(font);
    if let Ok(mut guard) = cache.write() {
        if guard.len() >= COLOR_FORMAT_CACHE_LIMIT {
            guard.clear();
        }
        guard.insert(key, fmt);
    }
    fmt
}

fn classify_uncached(font: &FontData) -> ColorGlyphFormat {
    let bytes = font.data.data();
    let Some(face) = face_offset(bytes, font.index) else {
        return ColorGlyphFormat::Monochrome;
    };
    let has = |tag: &[u8; 4]| table_present(bytes, face, tag);
    if has(b"COLR") && has(b"CPAL") {
        return ColorGlyphFormat::Colr;
    }
    if (has(b"CBDT") && has(b"CBLC")) || has(b"sbix") {
        return ColorGlyphFormat::Bitmap;
    }
    ColorGlyphFormat::Monochrome
}

/// 位图字形在当前字号下的绘制方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "bitmap-glyphs"), allow(dead_code))]
pub(crate) enum BitmapGlyphKind {
    /// PNG 位图；glifo 经字形图集解码并缓存。
    Png,
    /// 原始 BGRA 或掩码位图；glifo 不支持，回退到轮廓。
    Unsupported,
}

/// 一个字体在给定字号下的逐字形绘制能力。
///
/// 只对声明彩色位图的 run 构造。glifo 的位图分支会优先于轮廓，而 Vello GPU
/// 不能直接绘制 `Pixmap`；因此绘制层需要知道某个字形是否会走到 PNG 位图，
/// 以及没有 PNG 时是否有可见轮廓。分类本身来自 skrifa 的表读取，不改变
/// 整形、caret 或辅助功能偏移。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) struct ColorGlyphCapabilities<'a> {
    font: FontRef<'a>,
    size: f32,
}

#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
impl<'a> ColorGlyphCapabilities<'a> {
    /// 为 run 的字体与字号建立能力视图；无法解析的字体返回 `None`，由绘制层
    /// 按普通字形处理。
    pub(crate) fn new(font: &'a FontData, size: f32) -> Option<Self> {
        let font_ref = FontRef::from_index(font.data.data(), font.index).ok()?;
        Some(Self {
            font: font_ref,
            size,
        })
    }

    /// 该字形是否必须由替换标记绘制。
    ///
    /// COLR 表示优先且不经过 `Pixmap`，因此有 COLR 入口的字形总是可绘制。
    /// 否则按位图判断：PNG 位图在字号超出字形图集上限后不再使用（glifo
    /// 会直接绘制 Vello GPU 不支持的 `Pixmap`）；不支持的原始位图在没有
    /// 可见轮廓时两种表示都画不出来。其余情况交给 glifo 的位图/轮廓级联。
    pub(crate) fn replace_with_marker(&self, glyph_id: u32) -> bool {
        if self
            .font
            .color_glyphs()
            .get(GlyphId::new(glyph_id))
            .is_some()
        {
            return false;
        }
        match self.bitmap_kind(glyph_id) {
            Some(BitmapGlyphKind::Png) => self.size > ATLAS_MAX_FONT_SIZE,
            Some(BitmapGlyphKind::Unsupported) => !self.has_ink_outline(glyph_id),
            None => false,
        }
    }

    fn bitmap_kind(&self, glyph_id: u32) -> Option<BitmapGlyphKind> {
        let glyph = self
            .font
            .bitmap_strikes()
            .glyph_for_size(Size::new(self.size), GlyphId::new(glyph_id))?;
        Some(match glyph.data {
            #[cfg(feature = "bitmap-glyphs")]
            BitmapData::Png(_) => BitmapGlyphKind::Png,
            #[cfg(not(feature = "bitmap-glyphs"))]
            BitmapData::Png(_) => BitmapGlyphKind::Unsupported,
            BitmapData::Bgra(_) | BitmapData::Mask(_) => BitmapGlyphKind::Unsupported,
        })
    }

    /// 轮廓是否至少画出一次路径命令；空轮廓（如只有 advance 的空格字形）
    /// 不算可见回退。
    fn has_ink_outline(&self, glyph_id: u32) -> bool {
        let Some(outline) = self.font.outline_glyphs().get(GlyphId::new(glyph_id)) else {
            return false;
        };
        let mut pen = InkPen::default();
        outline
            .draw(skrifa::instance::Size::unscaled(), &mut pen)
            .is_ok()
            && pen.commands > 0
    }
}

/// glifo 的字形图集默认只缓存不超过 128 ppem 的字形；超过后位图分支会
/// 直接走 Vello GPU 不支持的 `Pixmap` 图像源。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
const ATLAS_MAX_FONT_SIZE: f32 = 128.0;

#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
#[derive(Default)]
struct InkPen {
    commands: usize,
}

impl OutlinePen for InkPen {
    fn move_to(&mut self, _x: f32, _y: f32) {
        self.commands += 1;
    }
    fn line_to(&mut self, _x: f32, _y: f32) {
        self.commands += 1;
    }
    fn quad_to(&mut self, _cx0: f32, _cy0: f32, _x: f32, _y: f32) {
        self.commands += 1;
    }
    fn curve_to(&mut self, _cx0: f32, _cy0: f32, _cx1: f32, _cy1: f32, _x: f32, _y: f32) {
        self.commands += 1;
    }
    fn close(&mut self) {
        self.commands += 1;
    }
}

/// 字体集合的 32 位偏移；单字体容器从 0 开始。
fn face_offset(bytes: &[u8], index: u32) -> Option<usize> {
    if bytes.get(..4)? != b"ttcf" {
        return Some(0);
    }
    let count = read_u32(bytes, 8)?;
    if index >= count {
        return None;
    }
    let offset = read_u32(bytes, 12 + usize::try_from(index).ok()? * 4)?;
    usize::try_from(offset)
        .ok()
        .filter(|offset| *offset < bytes.len())
}

/// 表目录中的 tag 是否指向一个非空且在容器内的表。
///
/// `numTables` 是外部输入；上限挡住损坏目录造成的长时间扫描。零长度或
/// 越界的表按缺失处理，让分类回退单色而不是信任坏数据。
fn table_present(bytes: &[u8], face: usize, tag: &[u8; 4]) -> bool {
    let Some(num_tables) = read_u16(bytes, face + 4) else {
        return false;
    };
    let num_tables = usize::from(num_tables);
    if num_tables > MAX_TABLES {
        return false;
    }
    for index in 0..num_tables {
        let Some(record) = face
            .checked_add(12)
            .and_then(|start| start.checked_add(index.checked_mul(16)?))
        else {
            return false;
        };
        if bytes.get(record..record + 4) != Some(tag.as_slice()) {
            continue;
        }
        let Some(offset) = read_u32(bytes, record + 8) else {
            return false;
        };
        let Some(length) = read_u32(bytes, record + 12) else {
            return false;
        };
        let Ok(offset) = usize::try_from(offset) else {
            return false;
        };
        let Ok(length) = usize::try_from(length) else {
            return false;
        };
        return length > 0
            && offset
                .checked_add(length)
                .is_some_and(|end| end <= bytes.len());
    }
    false
}

/// 目录记录上限；正常字体的表数远低于此值。
const MAX_TABLES: usize = 4096;

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    Some(u16::from_be_bytes(bytes.get(offset..end)?.try_into().ok()?))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    Some(u32::from_be_bytes(bytes.get(offset..end)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parley::fontique::Blob;

    use super::*;

    /// 只含表目录的最小 sfnt；表内容不参与分类。
    fn sfnt(tags: &[[u8; 4]]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        bytes.extend_from_slice(&(tags.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&[0; 6]);
        let table_start = 12 + tags.len() * 16;
        for (index, tag) in tags.iter().enumerate() {
            bytes.extend_from_slice(tag);
            bytes.extend_from_slice(&0_u32.to_be_bytes());
            bytes.extend_from_slice(&((table_start + index) as u32).to_be_bytes());
            bytes.extend_from_slice(&1_u32.to_be_bytes());
        }
        bytes.resize(table_start + tags.len(), 0);
        bytes
    }

    fn font(bytes: &[u8], index: u32) -> FontData {
        FontData::new(Blob::new(Arc::new(bytes.to_vec())), index)
    }

    #[test]
    fn colr_needs_its_palette_and_wins_over_bitmaps() {
        assert_eq!(
            classify(&font(&sfnt(&[*b"COLR", *b"CPAL", *b"CBDT", *b"CBLC"]), 0)),
            ColorGlyphFormat::Colr
        );
        assert_eq!(
            classify(&font(&sfnt(&[*b"COLR", *b"CBDT", *b"CBLC"]), 0)),
            ColorGlyphFormat::Bitmap,
            "a COLR table without CPAL falls through to the bitmap pair"
        );
    }

    #[test]
    fn bitmap_pairs_and_sbix_are_bitmap_formats() {
        assert_eq!(
            classify(&font(&sfnt(&[*b"CBDT", *b"CBLC"]), 0)),
            ColorGlyphFormat::Bitmap
        );
        assert_eq!(
            classify(&font(&sfnt(&[*b"CBDT"]), 0)),
            ColorGlyphFormat::Monochrome,
            "CBDT without CBLC cannot be located"
        );
        assert_eq!(
            classify(&font(&sfnt(&[*b"sbix"]), 0)),
            ColorGlyphFormat::Bitmap
        );
    }

    #[test]
    fn plain_outline_fonts_are_monochrome() {
        assert_eq!(
            classify(&font(&sfnt(&[*b"glyf", *b"cmap", *b"head"]), 0)),
            ColorGlyphFormat::Monochrome
        );
    }

    #[test]
    fn collection_offsets_select_the_requested_face() {
        let plain = sfnt(&[*b"glyf"]);
        let colored = sfnt(&[*b"COLR", *b"CPAL"]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"ttcf");
        bytes.extend_from_slice(&1_u16.to_be_bytes());
        bytes.extend_from_slice(&0_u16.to_be_bytes());
        bytes.extend_from_slice(&2_u32.to_be_bytes());
        let first = 20;
        let second = first + plain.len();
        bytes.extend_from_slice(&(first as u32).to_be_bytes());
        bytes.extend_from_slice(&(second as u32).to_be_bytes());
        bytes.extend_from_slice(&plain);
        bytes.extend_from_slice(&colored);
        assert_eq!(classify(&font(&bytes, 0)), ColorGlyphFormat::Monochrome);
        assert_eq!(classify(&font(&bytes, 1)), ColorGlyphFormat::Colr);
        assert_eq!(
            classify(&font(&bytes, 2)),
            ColorGlyphFormat::Monochrome,
            "an out-of-range collection index is not trusted"
        );
    }

    #[test]
    fn truncated_directories_and_tables_fall_back_to_monochrome() {
        let mut bytes = sfnt(&[*b"COLR", *b"CPAL"]);
        bytes.truncate(12);
        assert_eq!(classify(&font(&bytes, 0)), ColorGlyphFormat::Monochrome);

        let mut bytes = sfnt(&[*b"COLR", *b"CPAL"]);
        let record = 12 + 8;
        bytes[record..record + 4].copy_from_slice(&1_000_000_u32.to_be_bytes());
        assert_eq!(
            classify(&font(&bytes, 0)),
            ColorGlyphFormat::Monochrome,
            "an out-of-bounds table is treated as missing"
        );

        let mut bytes = sfnt(&[*b"COLR", *b"CPAL"]);
        bytes[4..6].copy_from_slice(&u16::MAX.to_be_bytes());
        assert_eq!(
            classify(&font(&bytes, 0)),
            ColorGlyphFormat::Monochrome,
            "an implausible table count is rejected"
        );
    }

    #[test]
    fn empty_fonts_are_monochrome() {
        assert_eq!(classify(&font(&[], 0)), ColorGlyphFormat::Monochrome);
    }
}
