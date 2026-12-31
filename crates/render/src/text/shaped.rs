//! 已整形文本结果（[`ShapedText`]）、行视觉几何与绝对坐标 glyph run 发射。

use std::sync::{Arc, OnceLock};

use parley::layout::PositionedLayoutItem;
use parley::{Affinity, Cursor, Layout, Selection};
use zenui_style::cascade::FontSmoothingVal;

use crate::layout::geometry::{Point, Rect};
use crate::scene::{PositionedGlyph, TextRun};

use super::transform::SourceMap;
use super::{CharRange, FONT_SIZE, LINE_HEIGHT, MAX_SYNTHETIC_OBLIQUE_DEG};

/// 源字符边界处的光标几何与所在行框纵向区间（单源供绘制、UIA 与无盲区命中测试复用）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapedCaretStop {
    pub(crate) source_index: usize,
    /// 紧贴字体内容盒（`ascent + descent`）的光标矩形。
    pub(crate) caret: Rect,
    /// 所在视觉行的非重叠 CSS 行框顶边（`block_min_coord`）。
    pub(crate) line_top: f32,
    /// 所在视觉行的非重叠 CSS 行框底边（`block_max_coord`）。
    pub(crate) line_bottom: f32,
}

/// 视觉行内单个可见字符簇的水平区间与源字符偏移（直接派生自 Parley 视觉簇，精确覆盖 LTR/RTL/BiDi/CRLF）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct VisualCharSpan {
    pub(crate) line_top: f32,
    pub(crate) line_bottom: f32,
    pub(crate) x0: f32,
    pub(crate) x1: f32,
    pub(crate) source_index: usize,
}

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
    /// 在 `shaped_text` 中合成注入的断词行尾 `'-'` 字节偏移（升序，均 `< visible_display_byte`）。
    inserted_hyphen_bytes: Box<[usize]>,
    /// 源文本中实际显示的字符数。
    visible: usize,
    /// 源文本字符总数。
    source: usize,
    /// 原点为 `(0, 0)` 时的已物化字形 run 懒缓存（跨帧零分配共享）。
    zero_runs: Arc<OnceLock<(FontSmoothingVal, Arc<[TextRun]>)>>,
}

impl ShapedText {
    pub(super) fn whole(
        layout: Layout<()>,
        display: String,
        map: SourceMap,
        inserted_hyphen_bytes: Vec<usize>,
    ) -> Self {
        let visible_display_byte = display.len();
        let source = map.source_chars();
        Self {
            layout: Arc::new(layout),
            shaped_text: Arc::from(display),
            map,
            visible_display_byte,
            inserted_hyphen_bytes: inserted_hyphen_bytes.into_boxed_slice(),
            visible: source,
            source,
            zero_runs: Arc::new(OnceLock::new()),
        }
    }

    pub(super) fn truncated(
        layout: Layout<()>,
        shaped_text: String,
        map: SourceMap,
        visible_display_byte: usize,
        visible_source_chars: usize,
        inserted_hyphen_bytes: Vec<usize>,
    ) -> Self {
        let source = map.source_chars();
        Self {
            layout: Arc::new(layout),
            shaped_text: Arc::from(shaped_text),
            map,
            visible_display_byte,
            inserted_hyphen_bytes: inserted_hyphen_bytes.into_boxed_slice(),
            visible: visible_source_chars.min(source),
            source,
            zero_runs: Arc::new(OnceLock::new()),
        }
    }

    /// 是否以省略号、自定义串或裁剪丢弃了源文本后缀。
    pub(crate) fn is_truncated(&self) -> bool {
        self.visible < self.source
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
    pub(crate) fn visible_chars(&self) -> usize {
        self.visible
    }

    /// 实际送入 Parley 整形的显示文本（供贪心宽区间缓存计算首词前进宽）。
    pub(super) fn shaped_text_str(&self) -> &str {
        &self.shaped_text
    }

    /// 实际送入 Parley 整形的显示文本。
    #[cfg(test)]
    pub(crate) fn display_text(&self) -> &str {
        &self.shaped_text
    }

    /// `display_text()` 中属于源文本可见前缀的字节上界（排除截断收尾串）。
    #[cfg(test)]
    pub(crate) fn visible_display_byte(&self) -> usize {
        self.visible_display_byte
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
        caret_stop_at_byte(&self.layout, origin, self.byte_of_source(source_char)).0
    }

    /// 整形文本中的词区间（源字符偏移，半开）。
    ///
    /// 过滤合成断词行尾 `'-'`（不将单个被断词的词拆成两段）、将保留制表位 `U+FFFC` 与全角空白视作
    /// 分隔符，并按 `(source_start, display_start)` 确定性合并 1-to-N 展开（如 `"ß" -> "SS"`）的词首标志。
    pub(crate) fn word_ranges(&self) -> Vec<(usize, usize)> {
        // `SourceMap::Identity` 下单趟 O(N) 预计算显示字节到源字符偏移的映射，
        // 避免逐簇调用 `chars().count()` 退化为 O(N²)。
        let identity_b2c = self.identity_visible_byte_to_char();
        let disp_to_src = |byte: usize| self.display_byte_to_source(identity_b2c.as_deref(), byte);
        let disp_range_to_src_end = |start: usize, end: usize| {
            self.display_range_to_source_end(identity_b2c.as_deref(), start, end)
        };

        let mut raw_clusters: Vec<(usize, usize, usize, bool, bool)> = Vec::new();
        for line in self.layout.lines() {
            for run in line.runs() {
                for cluster in run.clusters() {
                    let range = cluster.text_range();
                    if range.start >= self.visible_display_byte {
                        continue;
                    }
                    // 忽略合成插入的行尾连字符簇本身。
                    if self
                        .inserted_hyphen_bytes
                        .binary_search(&range.start)
                        .is_ok()
                    {
                        continue;
                    }
                    let follows_synthetic_hyphen = range.start > 0
                        && self
                            .inserted_hyphen_bytes
                            .binary_search(&(range.start - 1))
                            .is_ok();
                    let clamped_end = range.end.min(self.visible_display_byte);
                    let start = disp_to_src(range.start);
                    let end = disp_range_to_src_end(range.start, clamped_end);
                    let slice = self.shaped_text.get(range.start..clamped_end).unwrap_or("");
                    let is_tab_or_ws = slice == "\u{FFFC}"
                        || (!slice.is_empty() && slice.chars().all(char::is_whitespace));
                    let separator =
                        cluster.is_space_or_nbsp() || cluster.is_hard_line_break() || is_tab_or_ws;
                    let boundary = if follows_synthetic_hyphen {
                        false
                    } else {
                        cluster.is_word_boundary()
                    };
                    raw_clusters.push((start, range.start, end, boundary, separator));
                }
            }
        }
        // 保留模式下的 `\t` 以 `InlineBox`（`U+FFFC`）存在，可能不进入 `line.runs()`，显式补充为分隔符。
        let visible_slice = &self.shaped_text[..self.visible_display_byte];
        for (byte_pos, _) in visible_slice.match_indices('\u{FFFC}') {
            let start = disp_to_src(byte_pos);
            let tab_end = (byte_pos + '\u{FFFC}'.len_utf8()).min(self.visible_display_byte);
            let end = disp_range_to_src_end(byte_pos, tab_end);
            raw_clusters.push((start, byte_pos, end, true, true));
        }

        crate::sort_util::sort_by_u128_key(&mut raw_clusters, |c| {
            ((c.0 as u128) << 64) | (c.1 as u128)
        });
        let mut clusters: Vec<(usize, usize, bool, bool)> = Vec::with_capacity(raw_clusters.len());
        for (start, _disp_start, end, boundary, separator) in raw_clusters {
            if let Some(last) = clusters.last_mut()
                && last.0 == start
            {
                last.1 = last.1.max(end);
                last.2 |= boundary;
                last.3 &= separator;
            } else {
                clusters.push((start, end, boundary, separator));
            }
        }
        let mut ranges = Vec::new();
        for (index, cluster) in clusters.iter().enumerate() {
            let (start, mut end, boundary, separator) = *cluster;
            if !boundary || separator {
                continue;
            }
            for next in &clusters[index + 1..] {
                if next.2 || next.3 {
                    break;
                }
                end = end.max(next.1);
            }
            if start < end {
                ranges.push((start, end));
            }
        }
        ranges
    }

    /// 恒等映射下的可见字节→源字符查找表（避免逐簇 `chars().count()` 退化为 O(N²)）。
    fn identity_visible_byte_to_char(&self) -> Option<Vec<usize>> {
        matches!(self.map, SourceMap::Identity { .. }).then(|| {
            let vis = &self.shaped_text[..self.visible_display_byte];
            let mut table = vec![0usize; vis.len() + 1];
            let mut ci = 0usize;
            for (b, ch) in vis.char_indices() {
                for slot in &mut table[b..b + ch.len_utf8()] {
                    *slot = ci;
                }
                ci += 1;
            }
            table[vis.len()] = ci;
            table
        })
    }

    fn display_byte_to_source(&self, identity_b2c: Option<&[usize]>, byte: usize) -> usize {
        match identity_b2c {
            Some(table) => table[byte.min(self.visible_display_byte)].min(self.visible),
            None => self
                .map
                .display_byte_to_source_char(&self.shaped_text, byte, self.visible),
        }
    }

    fn display_range_to_source_end(
        &self,
        identity_b2c: Option<&[usize]>,
        start: usize,
        end: usize,
    ) -> usize {
        match identity_b2c {
            Some(table) => table[end.min(self.visible_display_byte)].min(self.visible),
            None => {
                self.map
                    .display_range_to_source_end(&self.shaped_text, start..end, self.visible)
            }
        }
    }

    /// 逻辑段落区间（源字符偏移半开、不含硬换行字符，与预处理保留的 `\n`/`\r\n`/`\r` 单源一致，
    /// 自动遵循 `white-space-collapse` 并夹紧到可见前缀）。
    pub(crate) fn paragraph_ranges(&self) -> Vec<(usize, usize)> {
        if self.visible == 0 {
            return Vec::new();
        }
        let identity_b2c = self.identity_visible_byte_to_char();
        let visible_slice = &self.shaped_text[..self.visible_display_byte];
        let mut ranges = Vec::new();
        let mut para_start = 0usize;
        for (nl_byte, _) in visible_slice.match_indices('\n') {
            let break_start = self.display_byte_to_source(identity_b2c.as_deref(), nl_byte);
            let break_end =
                self.display_range_to_source_end(identity_b2c.as_deref(), nl_byte, nl_byte + 1);
            ranges.push((para_start.min(break_start), break_start));
            para_start = break_end;
        }
        ranges.push((para_start.min(self.visible), self.visible));
        ranges
    }

    /// 源文本每个可见字符簇的视觉包围盒与源字符偏移（直接来自 Parley 视觉簇，O(N) 扫描，跳过零宽/硬换行/截断后缀）。
    pub(crate) fn visual_char_spans(&self, origin: Point) -> Vec<VisualCharSpan> {
        if self.visible == 0 {
            return Vec::new();
        }
        let identity_b2c = self.identity_visible_byte_to_char();

        let mut spans = Vec::new();
        for line in self.layout.lines() {
            let metrics = line.metrics();
            let (_, _, line_top, line_bottom) = line_caret_and_band(metrics, origin.y);
            let mut run_x = metrics.offset + metrics.inline_min_coord;
            for run in line.runs() {
                let mut cursor_x = run_x;
                for cluster in run.visual_clusters() {
                    let vis_x = cursor_x;
                    let adv = cluster.advance();
                    if adv.is_finite() {
                        cursor_x += adv;
                    }
                    let range = cluster.text_range();
                    if range.start >= self.visible_display_byte || cluster.is_hard_line_break() {
                        continue;
                    }
                    if self
                        .inserted_hyphen_bytes
                        .binary_search(&range.start)
                        .is_ok()
                    {
                        continue;
                    }
                    if !adv.is_finite() || adv <= 0.0 {
                        continue;
                    }
                    let source_index =
                        self.display_byte_to_source(identity_b2c.as_deref(), range.start);
                    if source_index >= self.visible {
                        continue;
                    }
                    spans.push(VisualCharSpan {
                        line_top,
                        line_bottom,
                        x0: origin.x + vis_x,
                        x1: origin.x + vis_x + adv,
                        source_index,
                    });
                }
                run_x += run.advance();
            }
        }
        spans
    }

    /// 测试专用参考实现：直接调用 Parley `Cluster::visual_offset()`，供单测验证 O(N) `visual_char_spans` 精确等价。
    #[cfg(test)]
    pub(super) fn visual_char_spans_reference(&self, origin: Point) -> Vec<(f32, f32)> {
        if self.visible == 0 {
            return Vec::new();
        }
        let identity_b2c = self.identity_visible_byte_to_char();
        let mut out = Vec::new();
        for line in self.layout.lines() {
            for run in line.runs() {
                for cluster in run.visual_clusters() {
                    let range = cluster.text_range();
                    if range.start >= self.visible_display_byte || cluster.is_hard_line_break() {
                        continue;
                    }
                    if self
                        .inserted_hyphen_bytes
                        .binary_search(&range.start)
                        .is_ok()
                    {
                        continue;
                    }
                    let adv = cluster.advance();
                    if !adv.is_finite() || adv <= 0.0 {
                        continue;
                    }
                    let Some(vis_x) = cluster.visual_offset() else {
                        continue;
                    };
                    let source_index =
                        self.display_byte_to_source(identity_b2c.as_deref(), range.start);
                    if source_index >= self.visible {
                        continue;
                    }
                    out.push((origin.x + vis_x, origin.x + vis_x + adv));
                }
            }
        }
        out
    }

    /// 源文本每个字符边界（含两端）的 caret 与所属行框纵向区间（`Identity` 与 `Mapped` 均严格 O(N)）。
    pub(crate) fn caret_stops_with_lines(&self, origin: Point) -> Vec<ShapedCaretStop> {
        let count = self.source_chars() + 1;
        let mut stops = Vec::with_capacity(count);
        match &self.map {
            SourceMap::Identity { .. } => {
                let vis_byte = self.visible_display_byte;
                let mut chars = self.shaped_text[..vis_byte].char_indices();
                for offset in 0..count {
                    let byte = chars.next().map_or(vis_byte, |(b, _)| b);
                    let (caret, line_top, line_bottom) =
                        caret_stop_at_byte(&self.layout, origin, byte);
                    stops.push(ShapedCaretStop {
                        source_index: offset,
                        caret,
                        line_top,
                        line_bottom,
                    });
                }
            }
            SourceMap::Mapped { .. } => {
                for offset in 0..count {
                    let byte = self.byte_of_source(offset);
                    let (caret, line_top, line_bottom) =
                        caret_stop_at_byte(&self.layout, origin, byte);
                    stops.push(ShapedCaretStop {
                        source_index: offset,
                        caret,
                        line_top,
                        line_bottom,
                    });
                }
            }
        }
        stops
    }

    /// 源文本每个字符边界（含两端）的 caret，索引是源字符偏移（`Identity` 与 `Mapped` 均严格 O(N)）。
    #[cfg(test)]
    pub(crate) fn caret_stops(&self, origin: Point) -> Vec<(usize, Rect)> {
        self.caret_stops_with_lines(origin)
            .into_iter()
            .map(|stop| (stop.source_index, stop.caret))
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

/// 返回原点 `origin` 处的不可变共享字形 run 切片；`origin == Point::ZERO` 时经 `OnceLock` 零分配复用。
pub(crate) fn runs_arc(
    shaped: &ShapedText,
    origin: Point,
    font_smoothing: FontSmoothingVal,
) -> Arc<[TextRun]> {
    if origin.x == 0.0 && origin.y == 0.0 {
        let (cached_smoothing, cached_runs) = shaped.zero_runs.get_or_init(|| {
            (
                font_smoothing,
                build_runs_arc(shaped, Point::ZERO, font_smoothing),
            )
        });
        if *cached_smoothing == font_smoothing {
            return Arc::clone(cached_runs);
        }
    }
    build_runs_arc(shaped, origin, font_smoothing)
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
            let synthesis = run.synthesis();
            let raw_skew = synthesis.skew().unwrap_or(0.0);
            let skew_degrees = if raw_skew.is_finite() {
                raw_skew.clamp(-MAX_SYNTHETIC_OBLIQUE_DEG, MAX_SYNTHETIC_OBLIQUE_DEG)
            } else {
                0.0
            };
            let embolden = synthesis.embolden();
            let glyphs: Arc<[PositionedGlyph]> = glyph_run
                .positioned_glyphs()
                .map(|glyph| PositionedGlyph {
                    id: glyph.id,
                    x: origin.x + glyph.x,
                    y: origin.y + glyph.y,
                    advance: glyph.advance,
                })
                .collect();
            runs.push(TextRun::from_glyphs_arc(
                run.font().clone(),
                run.font_size(),
                run.normalized_coords()
                    .iter()
                    .map(|coord| coord.to_bits())
                    .collect(),
                origin.y + glyph_run.baseline(),
                glyphs,
                skew_degrees,
                embolden,
                run.font_metrics().underline_size,
                font_smoothing,
            ));
        }
    }
    runs
}

fn build_runs_arc(
    shaped: &ShapedText,
    origin: Point,
    font_smoothing: FontSmoothingVal,
) -> Arc<[TextRun]> {
    let built = runs(shaped, origin, font_smoothing);
    if built.is_empty() {
        crate::scene::empty_text_runs_arc()
    } else {
        Arc::from(built)
    }
}

/// 直接从 Parley `Cursor::visual_clusters` 解析光标精确归属的视觉行，
/// 与 `Cursor::geometry` 的簇选择完全同源，彻底避免紧致行高（负行距）下按 `y` 误判到上一行。
fn cursor_line<'a>(cursor: Cursor, layout: &'a Layout<()>) -> Option<parley::Line<'a, ()>> {
    match cursor.visual_clusters(layout) {
        [Some(left), Some(right)] => {
            if left.is_end_of_line() {
                if left.is_soft_line_break() {
                    let cluster = if left.is_rtl() && cursor.affinity() == Affinity::Downstream
                        || !left.is_rtl() && cursor.affinity() == Affinity::Upstream
                    {
                        left
                    } else {
                        right
                    };
                    Some(cluster.line())
                } else {
                    Some(right.line())
                }
            } else {
                Some(left.line())
            }
        }
        [Some(left), None] if left.is_hard_line_break() => {
            layout.get(layout.len().saturating_sub(1))
        }
        [Some(left), _] => Some(left.line()),
        [_, Some(right)] => Some(right.line()),
        _ => layout.get(layout.len().saturating_sub(1)),
    }
}

/// 从行度量派生紧贴字形内容盒（`ascent + descent`）的光标纵坐标区间与非重叠 CSS 行框区间。
fn line_caret_and_band(m: &parley::LineMetrics, origin_y: f32) -> (f32, f32, f32, f32) {
    let block_top = origin_y + m.block_min_coord;
    let block_bottom = origin_y + m.block_max_coord.max(m.block_min_coord + m.line_height);
    let (caret_y0, caret_y1) = if m.content_block_max_coord > m.content_block_min_coord {
        (
            origin_y + m.content_block_min_coord,
            origin_y + m.content_block_max_coord,
        )
    } else if block_bottom > block_top {
        (block_top, block_bottom)
    } else {
        (block_top, block_top + 1.0)
    };
    let (line_top, line_bottom) = if block_bottom > block_top {
        (block_top, block_bottom)
    } else {
        (caret_y0, caret_y1)
    };
    (
        caret_y0,
        caret_y1.max(caret_y0 + 1.0),
        line_top,
        line_bottom.max(line_top + 1.0),
    )
}

/// 计算字节边界处的光标矩形与所属行框纵向区间。
///
/// 光标高度贴合字体内容盒（`content_block_min_coord..content_block_max_coord`，即基线上下
/// `ascent + descent`），避免被较大 `line-height` 的 half-leading 过度拉长；同时返回非重叠 CSS
/// 行框 `[line_top, line_bottom]` 供垂直优先命中测试在任意正/负行距下均无盲区且无跨行抢占。
fn caret_stop_at_byte(layout: &Layout<()>, origin: Point, byte: usize) -> (Rect, f32, f32) {
    let cursor = Cursor::from_byte_index(layout, byte, Affinity::Downstream);
    let geometry = cursor.geometry(layout, 1.0);
    let raw = to_rect(geometry, origin);
    if raw.width > 0.0 && raw.height > 0.0 {
        if let Some(line) = cursor_line(cursor, layout) {
            let (caret_y0, caret_y1, line_top, line_bottom) =
                line_caret_and_band(line.metrics(), origin.y);
            let caret = Rect::new(raw.x, caret_y0, raw.width, caret_y1 - caret_y0);
            return (caret, line_top, line_bottom);
        }
        return (raw, raw.y, raw.bottom());
    }
    fallback_caret_with_line(layout, origin)
}

fn to_rect(geometry: parley::BoundingBox, origin: Point) -> Rect {
    Rect::new(
        origin.x + geometry.x0 as f32,
        origin.y + geometry.y0 as f32,
        (geometry.x1 - geometry.x0) as f32,
        (geometry.y1 - geometry.y0) as f32,
    )
}

/// 空段落可能没有可用于几何的 cluster；用首行字体内容高度（缺省居中于默认行高）给出可见 caret。
fn fallback_caret_with_line(layout: &Layout<()>, origin: Point) -> (Rect, f32, f32) {
    if let Some(line) = layout.lines().next() {
        let m = line.metrics();
        let (y0, y1, line_top, line_bottom) = line_caret_and_band(m, origin.y);
        let caret = Rect::new(origin.x + m.offset, y0, 1.0, y1 - y0);
        return (caret, line_top, line_bottom);
    }
    let line_height = FONT_SIZE * LINE_HEIGHT;
    let glyph_height = (FONT_SIZE * 1.2).min(line_height);
    let top_inset = ((line_height - glyph_height) * 0.5).max(0.0);
    let caret = Rect::new(origin.x, origin.y + top_inset, 1.0, glyph_height);
    (caret, origin.y, origin.y + line_height)
}
