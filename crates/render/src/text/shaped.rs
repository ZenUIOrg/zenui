//! 已整形文本结果（[`ShapedText`]）、行视觉几何与绝对坐标 glyph run 发射。

use std::sync::Arc;

use parley::layout::PositionedLayoutItem;
use parley::{Affinity, Cursor, Layout, Selection};
use zenui_style::cascade::FontSmoothingVal;

use crate::layout::geometry::{Point, Rect};
use crate::scene::{PositionedGlyph, TextRun};

use super::transform::SourceMap;
use super::{CharRange, FONT_SIZE, LINE_HEIGHT, MAX_SYNTHETIC_OBLIQUE_DEG};

/// 一次已接受的显示文本整形结果。
///
/// `layout` 的源文本是 [`Self::shaped_text`]：可能经空白折叠、大小写变换、连字符注入或截断
/// 追加收尾串而与源文本不同；caret、selection 与词区间全部经 [`SourceMap`] 双向映射回原始
/// 源字符偏移空间，隐藏后缀折叠到可见前缀末尾，收尾串与行尾连字符绝不产生幻影偏移。
#[derive(Clone)]
pub(crate) struct ShapedText {
    layout: Arc<Layout<()>>,
    /// 实际参与整形的显示文本（截断时包含收尾串）。
    shaped_text: Arc<str>,
    /// 源字符偏移与显示字节偏移之间的单调双向映射。
    map: SourceMap,
    /// `shaped_text` 中属于源文本可见前缀的字节上界（排除截断收尾串）。
    visible_display_byte: usize,
    /// 源文本中实际显示的字符数。
    visible: usize,
    /// 源文本字符总数。
    source: usize,
}

impl ShapedText {
    pub(super) fn whole(layout: Layout<()>, display: String, map: SourceMap) -> Self {
        let visible_display_byte = display.len();
        let source = map.source_chars();
        Self {
            layout: Arc::new(layout),
            shaped_text: Arc::from(display),
            map,
            visible_display_byte,
            visible: source,
            source,
        }
    }

    pub(super) fn truncated(
        layout: Layout<()>,
        shaped_text: String,
        map: SourceMap,
        visible_display_byte: usize,
        visible_source_chars: usize,
    ) -> Self {
        let source = map.source_chars();
        Self {
            layout: Arc::new(layout),
            shaped_text: Arc::from(shaped_text),
            map,
            visible_display_byte,
            visible: visible_source_chars.min(source),
            source,
        }
    }

    /// 已接受布局。
    pub(crate) fn layout(&self) -> &Layout<()> {
        &self.layout
    }

    /// 源文本字符总数。
    pub(crate) fn source_chars(&self) -> usize {
        self.source
    }

    /// 源文本中实际显示的字符数；截断前的边界。
    #[cfg(test)]
    pub(crate) fn visible_chars(&self) -> usize {
        self.visible
    }

    /// 实际送入 Parley 整形的显示文本。
    #[cfg(test)]
    pub(crate) fn display_text(&self) -> &str {
        &self.shaped_text
    }

    /// 是否以省略号、自定义串或裁剪丢弃了源文本后缀。
    #[cfg(test)]
    pub(crate) fn is_truncated(&self) -> bool {
        self.visible < self.source
    }

    /// 源字符偏移处的整形文本字节偏移（隐藏后缀折叠至可见前缀末尾）。
    fn byte_of_source(&self, source_char: usize) -> usize {
        self.map.source_char_to_display_byte(
            &self.shaped_text,
            source_char,
            self.visible_display_byte,
        )
    }

    /// 源字符边界处的 caret 矩形；隐藏索引折叠到可见前缀末尾。
    pub(crate) fn caret(&self, origin: Point, source_char: usize) -> Rect {
        caret_at_byte(&self.layout, origin, self.byte_of_source(source_char))
    }

    /// 整形文本中的词区间（源字符偏移，半开）。
    pub(crate) fn word_ranges(&self) -> Vec<(usize, usize)> {
        let mut clusters: Vec<(usize, usize, bool, bool)> = Vec::new();
        for line in self.layout.lines() {
            for run in line.runs() {
                for cluster in run.clusters() {
                    let range = cluster.text_range();
                    let start = self.map.display_byte_to_source_char(
                        &self.shaped_text,
                        range.start,
                        self.visible,
                    );
                    let end = self.map.display_byte_to_source_char(
                        &self.shaped_text,
                        range.end,
                        self.visible,
                    );
                    clusters.push((
                        start,
                        end,
                        cluster.is_word_boundary(),
                        cluster.is_space_or_nbsp() || cluster.is_hard_line_break(),
                    ));
                }
            }
        }
        clusters.sort_unstable_by_key(|cluster| cluster.0);
        clusters.dedup_by_key(|cluster| cluster.0);
        let mut ranges = Vec::new();
        for (index, cluster) in clusters.iter().enumerate() {
            let (start, _, boundary, separator) = *cluster;
            if !boundary || separator {
                continue;
            }
            let end = clusters[index + 1..]
                .iter()
                .find(|next| next.2 || next.3)
                .map_or(self.visible, |next| next.0);
            if start < end {
                ranges.push((start, end));
            }
        }
        ranges
    }

    /// 源文本每个字符边界（含两端）的 caret，索引是源字符偏移。
    pub(crate) fn caret_stops(&self, origin: Point) -> Vec<(usize, Rect)> {
        (0..=self.source_chars())
            .map(|offset| {
                let byte = self.byte_of_source(offset);
                (offset, caret_at_byte(&self.layout, origin, byte))
            })
            .collect()
    }

    /// 源字符范围对应的 selection 矩形；隐藏部分折叠到可见前缀后没有几何。
    pub(crate) fn selection(&self, origin: Point, range: CharRange) -> Vec<Rect> {
        if range.is_empty() {
            return Vec::new();
        }
        let anchor = Cursor::from_byte_index(
            &self.layout,
            self.byte_of_source(range.start()),
            Affinity::Downstream,
        );
        let focus = Cursor::from_byte_index(
            &self.layout,
            self.byte_of_source(range.end()),
            Affinity::Downstream,
        );
        Selection::new(anchor, focus)
            .geometry(&self.layout)
            .into_iter()
            .map(|(geometry, _line)| to_rect(geometry, origin))
            .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
            .collect()
    }
}

/// 一行已定位字形覆盖的视觉范围与基线。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineGeometry {
    /// 行基线（含原点的绝对 y）。
    pub(crate) baseline: f32,
    /// 行内字形的最小左缘（含原点）。
    pub(crate) left: f32,
    /// 行内字形的最大右缘（含原点）。
    pub(crate) right: f32,
    /// 字体度量表声明的下划线粗细（逻辑像素；无效或缺失时为 `0.0`）。
    pub(crate) underline_thickness: f32,
}

/// 每一非空文本行的视觉范围；装饰线按这些范围发射。
pub(crate) fn line_geometry(layout: &Layout<()>, origin: Point) -> Vec<LineGeometry> {
    let mut lines = Vec::new();
    for line in layout.lines() {
        let mut baseline = None;
        let mut left = f32::MAX;
        let mut right = f32::MIN;
        let mut underline_thickness = 0.0_f32;
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            baseline.get_or_insert(origin.y + glyph_run.baseline());
            if underline_thickness <= 0.0 {
                let u = glyph_run.run().font_metrics().underline_size;
                if u.is_finite() && u > 0.0 {
                    underline_thickness = u;
                }
            }
            for glyph in glyph_run.positioned_glyphs() {
                left = left.min(origin.x + glyph.x);
                right = right.max(origin.x + glyph.x + glyph.advance);
            }
        }
        if let Some(baseline) = baseline
            && left < right
        {
            lines.push(LineGeometry {
                baseline,
                left,
                right,
                underline_thickness,
            });
        }
    }
    lines
}

/// 把已断行的显示文本转换成绝对坐标的 glyph run（附带 `-webkit-font-smoothing` 渲染提示）。
pub(crate) fn runs(
    shaped: &ShapedText,
    origin: Point,
    font_smoothing: FontSmoothingVal,
) -> Vec<TextRun> {
    let mut runs = Vec::new();
    for line in shaped.layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                continue;
            };
            let run = glyph_run.run();
            let raw_skew = run.synthesis().skew().unwrap_or(0.0);
            let skew_degrees = if raw_skew.is_finite() {
                raw_skew.clamp(-MAX_SYNTHETIC_OBLIQUE_DEG, MAX_SYNTHETIC_OBLIQUE_DEG)
            } else {
                0.0
            };
            runs.push(TextRun::new(
                run.font().clone(),
                run.font_size(),
                run.normalized_coords()
                    .iter()
                    .map(|coord| coord.to_bits())
                    .collect(),
                origin.y + glyph_run.baseline(),
                glyph_run
                    .positioned_glyphs()
                    .map(|glyph| PositionedGlyph {
                        id: glyph.id,
                        x: origin.x + glyph.x,
                        y: origin.y + glyph.y,
                        advance: glyph.advance,
                    })
                    .collect(),
                skew_degrees,
                run.font_metrics().underline_size,
                font_smoothing,
            ));
        }
    }
    runs
}

fn caret_at_byte(layout: &Layout<()>, origin: Point, byte: usize) -> Rect {
    let geometry =
        Cursor::from_byte_index(layout, byte, Affinity::Downstream).geometry(layout, 1.0);
    let rect = to_rect(geometry, origin);
    if rect.width > 0.0 && rect.height > 0.0 {
        rect
    } else {
        fallback_caret(layout, origin)
    }
}

fn to_rect(geometry: parley::BoundingBox, origin: Point) -> Rect {
    Rect::new(
        origin.x + geometry.x0 as f32,
        origin.y + geometry.y0 as f32,
        (geometry.x1 - geometry.x0) as f32,
        (geometry.y1 - geometry.y0) as f32,
    )
}

/// 空段落可能没有可用于几何的 cluster；用首行行高给出一个可见 caret。
fn fallback_caret(layout: &Layout<()>, origin: Point) -> Rect {
    let height = layout
        .lines()
        .next()
        .map_or(FONT_SIZE * LINE_HEIGHT, |line| line.metrics().line_height);
    Rect::new(origin.x, origin.y, 1.0, height)
}
