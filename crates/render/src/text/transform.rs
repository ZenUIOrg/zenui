//! CSS Text 3/4 文本预处理管线：空白折叠、大小写与日文变换、合成小型大写、
//! 软连字符提取、制表位占位与双向无损 [`SourceMap`] 映射。
//!
//! 全部字符增删与 1-to-N / N-to-1 展开（如 `"ß" -> "SS"`、连续空白折叠、`\u{00AD}` 隐藏）
//! 均通过单源 [`SourceMap`] 与源字符索引双向对应，保证 caret、selection、词区间与 UIA
//! 偏移在任意变换、连字符与截断组合下均严格对齐源文本。

use std::ops::Range;

use icu_properties::props::{CaseIgnorable, Cased, WordBreak};
use icu_properties::{CodePointMapData, CodePointSetData};
use zenui_style::cascade::{HyphensVal, TextTransformVal, WhiteSpaceCollapseVal};

use super::hyphen::{HyphenationProvider, collect_auto_hyphen_points};
use super::opentype::SyntheticCapsMode;

/// 源文本字符偏移（`0..=source_chars`）与显示/整形 UTF-8 字节偏移（`0..=display_bytes`）
/// 之间的单调双向映射。
#[derive(Clone, Debug)]
pub(crate) enum SourceMap {
    /// 显示文本与源文本字符一一对应且字节完全相同（零额外堆分配快路径）。
    Identity { source_chars: usize },
    /// 经过空白折叠、大小写展开、连字符插入或制表位替换的通用单调映射。
    Mapped {
        source_chars: usize,
        /// 长度 `source_chars + 1`：每个源字符边界对应的显示文本 UTF-8 字节偏移。
        source_to_display_byte: Box<[usize]>,
        /// 长度 `display_bytes + 1`：每个显示字节偏移对应的源字符索引（向上对齐到字符起点）。
        display_byte_to_source_char: Box<[usize]>,
        /// 长度 `display_bytes`：每个显示字节所属源字符的独占结束索引（不跨过被折叠/剥离的源字符）。
        display_byte_to_source_end: Box<[usize]>,
    },
}

impl SourceMap {
    /// 构造恒等映射。
    pub(crate) const fn identity(source_chars: usize) -> Self {
        Self::Identity { source_chars }
    }

    /// 源文本字符总数。
    pub(crate) const fn source_chars(&self) -> usize {
        match self {
            Self::Identity { source_chars } | Self::Mapped { source_chars, .. } => *source_chars,
        }
    }

    /// 将源字符偏移（`0..=source_chars`）映射到显示文本 UTF-8 字节偏移，
    /// 并按可见上限 `visible_display_byte` 折叠被截断后缀。
    pub(crate) fn source_char_to_display_byte(
        &self,
        display: &str,
        source_char: usize,
        visible_display_byte: usize,
    ) -> usize {
        let raw = match self {
            Self::Identity { source_chars } => {
                let clamped = source_char.min(*source_chars);
                byte_of_char(display, clamped)
            }
            Self::Mapped {
                source_to_display_byte,
                ..
            } => {
                let idx = source_char.min(source_to_display_byte.len().saturating_sub(1));
                source_to_display_byte[idx]
            }
        };
        raw.min(visible_display_byte)
    }

    /// 将显示文本 UTF-8 字节偏移映射回源字符偏移（夹紧至 `0..=visible_source_chars`）。
    pub(crate) fn display_byte_to_source_char(
        &self,
        display: &str,
        display_byte: usize,
        visible_source_chars: usize,
    ) -> usize {
        let raw = match self {
            Self::Identity { .. } => {
                let clamped = floor_char_boundary(display, display_byte);
                display[..clamped].chars().count()
            }
            Self::Mapped {
                display_byte_to_source_char,
                ..
            } => {
                let idx = display_byte.min(display_byte_to_source_char.len().saturating_sub(1));
                display_byte_to_source_char[idx]
            }
        };
        raw.min(visible_source_chars)
    }

    /// 将显示字节半开区间映射为其覆盖源字符的独占结束索引（绝不吞并区间之后被折叠的空白或硬换行）。
    pub(crate) fn display_range_to_source_end(
        &self,
        display: &str,
        byte_range: Range<usize>,
        visible_source_chars: usize,
    ) -> usize {
        match self {
            Self::Identity { .. } => {
                self.display_byte_to_source_char(display, byte_range.end, visible_source_chars)
            }
            Self::Mapped {
                display_byte_to_source_end,
                ..
            } => {
                if byte_range.is_empty() || display_byte_to_source_end.is_empty() {
                    return self.display_byte_to_source_char(
                        display,
                        byte_range.start,
                        visible_source_chars,
                    );
                }
                let last = (byte_range.end - 1).min(display_byte_to_source_end.len() - 1);
                display_byte_to_source_end[last].min(visible_source_chars)
            }
        }
    }

    /// 判断显示字节偏移 `byte` 是否恰好落在某源字符边界上（避免截断切开 1-to-N 展开字符如 `"ß" -> "SS"`）。
    pub(crate) fn is_source_boundary(&self, display: &str, byte: usize) -> bool {
        if byte > display.len() || !display.is_char_boundary(byte) {
            return false;
        }
        match self {
            Self::Identity { .. } => true,
            Self::Mapped {
                source_to_display_byte,
                display_byte_to_source_char,
                ..
            } => {
                let sc = display_byte_to_source_char[byte];
                source_to_display_byte.get(sc).copied() == Some(byte)
            }
        }
    }

    /// 向下对齐到不大于 `byte` 的最大合法源字符边界显示字节偏移。
    pub(crate) fn floor_source_boundary(&self, display: &str, byte: usize) -> usize {
        let clamped = floor_char_boundary(display, byte);
        match self {
            Self::Identity { .. } => clamped,
            Self::Mapped {
                source_to_display_byte,
                display_byte_to_source_char,
                ..
            } => {
                let sc = display_byte_to_source_char[clamped];
                let mapped = source_to_display_byte.get(sc).copied().unwrap_or(0);
                if mapped <= clamped {
                    mapped
                } else {
                    // `clamped` 落在插入字节之前（例如合成连字符起点），直接保留该字符边界。
                    clamped
                }
            }
        }
    }

    /// 在指定显示字节位置插入非源字符（如自动断词行尾 `'-'`）后在 O(N) 内重建一致映射。
    ///
    /// 插入的新字符映射到紧邻其前的源字符边界，不产生幻影 caret 停靠点，也不跨过被折叠的空白。
    pub(crate) fn with_inserted_display_bytes(
        &self,
        old_display: &str,
        insertions: &[(usize, usize)],
    ) -> Self {
        if insertions.is_empty() {
            return self.clone();
        }
        debug_assert!(insertions.windows(2).all(|w| w[0].0 <= w[1].0));
        let source_chars = self.source_chars();
        let old_len = old_display.len();
        let added_total: usize = insertions.iter().map(|&(_, len)| len).sum();
        let new_len = old_len + added_total;

        // 单调游标一次线性扫描计算累计插入偏移：恰好落在插入点之后的边界向右推移。
        let mut ins_cursor = 0usize;
        let mut acc_shift = 0usize;
        let mut shift_at = |old_byte: usize| -> usize {
            while ins_cursor < insertions.len() && insertions[ins_cursor].0 <= old_byte {
                acc_shift += insertions[ins_cursor].1;
                ins_cursor += 1;
            }
            acc_shift
        };

        let (s2d, old_d2s_owned, old_d2s_end_owned);
        let (old_d2s, old_d2s_end): (&[usize], &[usize]) = match self {
            Self::Identity { .. } => {
                let mut id_s2d = Vec::with_capacity(source_chars + 1);
                let mut id_d2s = Vec::with_capacity(old_len + 1);
                let mut id_d2s_end = Vec::with_capacity(old_len);
                for (ci, (byte_idx, ch)) in old_display.char_indices().enumerate() {
                    id_s2d.push(byte_idx + shift_at(byte_idx));
                    for _ in 0..ch.len_utf8() {
                        id_d2s.push(ci);
                        id_d2s_end.push(ci + 1);
                    }
                }
                id_s2d.push(old_len + shift_at(old_len));
                id_d2s.push(source_chars);
                s2d = id_s2d;
                old_d2s_owned = id_d2s;
                old_d2s_end_owned = id_d2s_end;
                (&old_d2s_owned, &old_d2s_end_owned)
            }
            Self::Mapped {
                source_to_display_byte,
                display_byte_to_source_char,
                display_byte_to_source_end,
                ..
            } => {
                debug_assert!(source_to_display_byte.windows(2).all(|w| w[0] <= w[1]));
                s2d = source_to_display_byte
                    .iter()
                    .map(|&old_b| old_b + shift_at(old_b))
                    .collect();
                (display_byte_to_source_char, display_byte_to_source_end)
            }
        };

        let mut d2s = Vec::with_capacity(new_len + 1);
        let mut d2s_end = Vec::with_capacity(new_len);
        let mut ins_idx = 0usize;
        for old_b in 0..=old_len {
            let src_c = old_d2s[old_b];
            while ins_idx < insertions.len() && insertions[ins_idx].0 == old_b {
                let ins_len = insertions[ins_idx].1;
                for _ in 0..ins_len {
                    d2s.push(src_c);
                    d2s_end.push(src_c);
                }
                ins_idx += 1;
            }
            d2s.push(src_c);
            if old_b < old_len {
                d2s_end.push(old_d2s_end[old_b]);
            }
        }
        debug_assert_eq!(d2s.len(), new_len + 1);
        debug_assert_eq!(d2s_end.len(), new_len);

        Self::Mapped {
            source_chars,
            source_to_display_byte: s2d.into_boxed_slice(),
            display_byte_to_source_char: d2s.into_boxed_slice(),
            display_byte_to_source_end: d2s_end.into_boxed_slice(),
        }
    }
}

/// 预处理后的可整形文本及其附带元数据。
#[derive(Clone, Debug)]
pub(crate) struct PreparedText {
    /// 送入 Parley 整形的显示文本（已应用空白折叠、大小写变换、软连字符剥离与保留态 `\t -> U+FFFC`）。
    pub(crate) display: String,
    /// 源字符与显示字节之间的单调双向映射。
    pub(crate) map: SourceMap,
    /// 需施加合成小型大写缩放（`0.8 * font_size`）的显示字节区间。
    pub(crate) small_cap_ranges: Vec<Range<usize>>,
    /// 显示文本中允许断词插入行尾连字符 `'-'` 的合法 UTF-8 字节偏移（升序、去重）。
    pub(crate) hyphen_points: Vec<usize>,
    /// 保留空白模式下被替换为 `U+FFFC` 的制表符显示字节偏移（升序）。
    pub(crate) tab_offsets: Vec<usize>,
}

/// 指示当前空白折叠模式是否将 `\t` 保留为制表位而非转换为普通空格。
///
/// CSS Text 4 中仅 `preserve` 与 `break-spaces` 保留制表位；`preserve-spaces`
/// 保留空格序列，但必须将 `\t` 与段换行符均转换为普通空格。
#[inline]
pub(crate) const fn preserves_tabs(collapse: WhiteSpaceCollapseVal) -> bool {
    matches!(
        collapse,
        WhiteSpaceCollapseVal::Preserve | WhiteSpaceCollapseVal::BreakSpaces
    )
}

/// 对输入文本执行完整 CSS Text 3/4 预处理并生成精确 [`SourceMap`]。
pub(crate) fn prepare_text(
    source: &str,
    collapse: WhiteSpaceCollapseVal,
    transform: TextTransformVal,
    synthetic_caps: SyntheticCapsMode,
    hyphens: HyphensVal,
    hyphenator: Option<&dyn HyphenationProvider>,
) -> PreparedText {
    let source_chars = source.chars().count();
    let has_soft_hyphen = source.contains('\u{00AD}');
    let has_tab = preserves_tabs(collapse) && source.contains('\t');

    let has_auto_hyphen =
        hyphens == HyphensVal::Auto && (cfg!(feature = "hyphenation-en") || hyphenator.is_some());

    // 快路径：无变换、无合成小型大写、无软连字符、无需自动断词、无制表位、无需空白改写。
    if transform == TextTransformVal::None
        && synthetic_caps == SyntheticCapsMode::None
        && !has_soft_hyphen
        && !has_auto_hyphen
        && !has_tab
        && is_whitespace_already_canonical(source, collapse)
    {
        return PreparedText {
            display: source.to_owned(),
            map: SourceMap::identity(source_chars),
            small_cap_ranges: Vec::new(),
            hyphen_points: Vec::new(),
            tab_offsets: Vec::new(),
        };
    }

    // 阶段 1：按字符流执行 Phase I 空白折叠，记录每个输出字符对应的半开源字符跨度 `(src_start, src_end)`。
    let phase1 = collapse_whitespace_phase1(source, collapse);

    // 阶段 2–5：顺序执行 `text-transform`、合成小型大写、软连字符提取与 `\t -> U+FFFC`。
    let mut display = String::with_capacity(source.len());
    let mut source_to_display_byte = vec![0usize; source_chars + 1];
    let mut display_byte_to_source_char: Vec<usize> = Vec::with_capacity(source.len() + 1);
    let mut display_byte_to_source_end: Vec<usize> = Vec::with_capacity(source.len());
    let mut small_cap_ranges: Vec<Range<usize>> = Vec::new();
    let mut manual_hyphen_points: Vec<usize> = Vec::new();
    let mut tab_offsets: Vec<usize> = Vec::new();

    // 先把每个源字符起点初始化为 `usize::MAX`，处理后按单调右边界回填。
    source_to_display_byte.fill(usize::MAX);
    source_to_display_byte[0] = 0;

    let mut at_word_start = true;
    let chars_len = phase1.len();
    let mut idx = 0usize;

    while idx < chars_len {
        let (ch, src_idx, mut src_end) = phase1[idx];
        let out_start = display.len();
        if source_to_display_byte[src_idx] == usize::MAX {
            source_to_display_byte[src_idx] = out_start;
        }
        // 多源字符折叠出的硬换行（如 `\r\n`）内部偏移必须锚定到该换行起点（行尾），
        // 避免末尾向右回填把 `\r|\n` 推入下一行首字节而拆裂 CRLF。
        if ch == '\n' && src_end > src_idx + 1 {
            for slot in &mut source_to_display_byte[src_idx..src_end] {
                if *slot == usize::MAX {
                    *slot = out_start;
                }
            }
        }

        // 软连字符 `\u{00AD}`：绝不留入未断行的显示文本（避免零宽扰动与多余字形），
        // 仅在 `manual` / `auto` 下记录候选断词点。
        if ch == '\u{00AD}' {
            if hyphens != HyphensVal::None
                && !display.is_empty()
                && manual_hyphen_points.last().copied() != Some(out_start)
            {
                manual_hyphen_points.push(out_start);
            }
            idx += 1;
            continue;
        }

        // 保留模式下的 `\t`：替换为单个 `U+FFFC` 以便 Parley `InlineBox` 精确施加列对齐制表位。
        if ch == '\t' && preserves_tabs(collapse) {
            tab_offsets.push(out_start);
            push_mapped_char(
                &mut display,
                &mut display_byte_to_source_char,
                &mut display_byte_to_source_end,
                '\u{FFFC}',
                src_idx,
                src_end,
            );
            at_word_start = true;
            idx += 1;
            continue;
        }

        // 收集当前字符经 `text-transform` 变换后的输出字符序列。
        // 仅在真正需要上下文的 `Lowercase`（`Σ`）与 `Capitalize`（词内撇号）按需扫描，
        // 避免无关变换和长组合附加符序列上的无谓遍历并保持严格线性最坏复杂度。
        let next_ch = phase1.get(idx + 1).map(|&(c, _, _)| c);
        let mut transformed = ['\0'; 4];
        let mut t_len = 0usize;
        let mut step = 1usize;

        match transform {
            TextTransformVal::None => {
                transformed[0] = ch;
                t_len = 1;
            }
            TextTransformVal::Uppercase => {
                for up in ch.to_uppercase() {
                    if t_len < transformed.len() {
                        transformed[t_len] = up;
                        t_len += 1;
                    }
                }
            }
            TextTransformVal::Lowercase => {
                // 希腊语词尾小写 Σ -> ς（CSS Text 3 / Unicode SpecialCasing Final_Sigma）：
                // 跳过 Unicode Case_Ignorable 字符判定前后是否存在 Cased 字符。
                if ch == 'Σ'
                    && has_cased_across_case_ignorable(&phase1, idx, false)
                    && !has_cased_across_case_ignorable(&phase1, idx, true)
                {
                    transformed[0] = 'ς';
                    t_len = 1;
                } else {
                    for lo in ch.to_lowercase() {
                        if t_len < transformed.len() {
                            transformed[t_len] = lo;
                            t_len += 1;
                        }
                    }
                }
            }
            TextTransformVal::Capitalize => {
                if at_word_start && ch.is_lowercase() {
                    for up in ch.to_uppercase() {
                        if t_len < transformed.len() {
                            transformed[t_len] = up;
                            t_len += 1;
                        }
                    }
                } else {
                    transformed[0] = ch;
                    t_len = 1;
                }
            }
            TextTransformVal::FullWidth => {
                let (fw, consumed_extra) = to_full_width(ch, next_ch);
                if consumed_extra {
                    step = 2;
                    src_end = phase1[idx + 1].2;
                }
                transformed[0] = fw;
                t_len = 1;
            }
            TextTransformVal::FullSizeKana => {
                transformed[0] = to_full_size_kana(ch);
                t_len = 1;
            }
        }

        // 更新 `capitalize` 词首状态：字母/数字/词中 UAX-29 Extend|Format|ZWJ/词内撇号保持词中，
        // 撇号前后跨过 Extend|Format|ZWJ（不跨过引号或 ZWSP）检查是否为有大小写字母。
        if transform == TextTransformVal::Capitalize {
            let in_word = ch.is_alphanumeric()
                || (!at_word_start && is_word_extend_or_format(ch))
                || (matches!(ch, '\'' | '\u{2019}')
                    && adjacent_word_char_across_extend(&phase1, idx, false)
                        .is_some_and(is_cased_letter)
                    && adjacent_word_char_across_extend(&phase1, idx, true)
                        .is_some_and(is_cased_letter));
            at_word_start = !in_word;
        }

        // 施加合成小型大写（若字体原生缺少 `smcp`/`c2sc`/`pcap`/`c2pc`）：
        // 仅作用于 Unicode `Cased` 字符，绝不缩小时/日/韩/阿/希伯来等无大小写文字。
        for &tc in &transformed[..t_len] {
            let needs_small_cap = match synthetic_caps {
                SyntheticCapsMode::None => false,
                SyntheticCapsMode::LowercaseOnly => tc.is_lowercase(),
                SyntheticCapsMode::AllLetters => is_cased_letter(tc),
            };
            if needs_small_cap {
                let range_start = display.len();
                for up in tc.to_uppercase() {
                    push_mapped_char(
                        &mut display,
                        &mut display_byte_to_source_char,
                        &mut display_byte_to_source_end,
                        up,
                        src_idx,
                        src_end,
                    );
                }
                let range_end = display.len();
                push_merged_range(&mut small_cap_ranges, range_start..range_end);
            } else {
                push_mapped_char(
                    &mut display,
                    &mut display_byte_to_source_char,
                    &mut display_byte_to_source_end,
                    tc,
                    src_idx,
                    src_end,
                );
            }
        }
        idx += step;
    }

    let final_len = display.len();
    display_byte_to_source_char.push(source_chars);
    source_to_display_byte[source_chars] = final_len;
    // 对被折叠或剥离而未直接发射输出的源字符边界，向右对齐到后继首个显示字节。
    for i in (0..source_chars).rev() {
        if source_to_display_byte[i] == usize::MAX {
            source_to_display_byte[i] = source_to_display_byte[i + 1];
        }
    }
    debug_assert_eq!(display_byte_to_source_char.len(), final_len + 1);
    debug_assert_eq!(display_byte_to_source_end.len(), final_len);

    let map = SourceMap::Mapped {
        source_chars,
        source_to_display_byte: source_to_display_byte.into_boxed_slice(),
        display_byte_to_source_char: display_byte_to_source_char.into_boxed_slice(),
        display_byte_to_source_end: display_byte_to_source_end.into_boxed_slice(),
    };

    // 单源过滤断词点：绝不落在 1-to-N 展开内部（如 `"ß" -> "SS"`、`"ﬃ" -> "FFI"`）或尾部无有效字符处。
    let mut hyphen_points = match hyphens {
        HyphensVal::None => Vec::new(),
        HyphensVal::Manual => manual_hyphen_points,
        HyphensVal::Auto => {
            let mut pts = collect_auto_hyphen_points(&display, hyphenator);
            pts.extend(manual_hyphen_points);
            pts.sort_unstable();
            pts.dedup();
            pts
        }
    };
    let last_vis = last_visible_byte(&display);
    hyphen_points.retain(|&b| b > 0 && b < last_vis && map.is_source_boundary(&display, b));

    PreparedText {
        display,
        map,
        small_cap_ranges,
        hyphen_points,
        tab_offsets,
    }
}

fn push_mapped_char(
    display: &mut String,
    d2s: &mut Vec<usize>,
    d2s_end: &mut Vec<usize>,
    ch: char,
    src_start: usize,
    src_end: usize,
) {
    let before = display.len();
    display.push(ch);
    let added = display.len() - before;
    for _ in 0..added {
        d2s.push(src_start);
        d2s_end.push(src_end);
    }
}

fn push_merged_range(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = ranges.last_mut()
        && last.end == range.start
    {
        last.end = range.end;
        return;
    }
    ranges.push(range);
}

fn is_whitespace_already_canonical(text: &str, collapse: WhiteSpaceCollapseVal) -> bool {
    match collapse {
        WhiteSpaceCollapseVal::Preserve | WhiteSpaceCollapseVal::BreakSpaces => {
            !text.contains('\r')
        }
        WhiteSpaceCollapseVal::PreserveSpaces => !text.contains(['\r', '\n', '\t']),
        WhiteSpaceCollapseVal::PreserveBreaks => {
            if text.contains(['\r', '\t']) {
                return false;
            }
            let bytes = text.as_bytes();
            if bytes.first() == Some(&b' ') || bytes.last() == Some(&b' ') {
                return false;
            }
            for i in 0..bytes.len() {
                if bytes[i] == b' ' {
                    if i + 1 < bytes.len() && (bytes[i + 1] == b' ' || bytes[i + 1] == b'\n') {
                        return false;
                    }
                    if i > 0 && bytes[i - 1] == b'\n' {
                        return false;
                    }
                }
            }
            true
        }
        WhiteSpaceCollapseVal::Collapse => {
            if text.contains(['\r', '\n', '\t']) {
                return false;
            }
            let bytes = text.as_bytes();
            if bytes.first() == Some(&b' ') || bytes.last() == Some(&b' ') {
                return false;
            }
            !bytes.windows(2).any(|w| w == b"  ")
        }
    }
}

/// Phase I 空白折叠（CSS Text 4）：返回 `(输出字符, 源起始索引, 源结束索引)` 列表。
fn collapse_whitespace_phase1(
    source: &str,
    collapse: WhiteSpaceCollapseVal,
) -> Vec<(char, usize, usize)> {
    // 第一步：统一规范化 `\r\n` 与孤立 `\r` 为 `\n`，保持精确半开源字符跨度。
    let mut normalized: Vec<(char, usize, usize)> = Vec::with_capacity(source.len());
    let mut iter = source.chars().enumerate().peekable();
    while let Some((idx, ch)) = iter.next() {
        if ch == '\r' {
            let end = if matches!(iter.peek(), Some(&(_, '\n'))) {
                iter.next();
                idx + 2
            } else {
                idx + 1
            };
            normalized.push(('\n', idx, end));
        } else {
            normalized.push((ch, idx, idx + 1));
        }
    }

    match collapse {
        WhiteSpaceCollapseVal::Preserve | WhiteSpaceCollapseVal::BreakSpaces => normalized,
        WhiteSpaceCollapseVal::PreserveSpaces => normalized
            .into_iter()
            .map(|(ch, s, e)| (if matches!(ch, '\n' | '\t') { ' ' } else { ch }, s, e))
            .collect(),
        WhiteSpaceCollapseVal::PreserveBreaks => {
            let mut out: Vec<(char, usize, usize)> = Vec::with_capacity(normalized.len());
            let mut after_break = true;
            let mut prev_space = false;
            for (ch, s, e) in normalized {
                match ch {
                    '\n' => {
                        // 去除硬换行前的可折叠空白。
                        if matches!(out.last(), Some(&(' ', _, _))) {
                            out.pop();
                        }
                        out.push(('\n', s, e));
                        after_break = true;
                        prev_space = false;
                    }
                    ' ' | '\t' => {
                        if after_break || prev_space {
                            continue;
                        }
                        out.push((' ', s, e));
                        prev_space = true;
                    }
                    other => {
                        out.push((other, s, e));
                        after_break = false;
                        prev_space = false;
                    }
                }
            }
            if matches!(out.last(), Some(&(' ', _, _))) {
                out.pop();
            }
            out
        }
        WhiteSpaceCollapseVal::Collapse => {
            let mut out: Vec<(char, usize, usize)> = Vec::with_capacity(normalized.len());
            let mut prev_space = false;
            let len = normalized.len();
            let mut i = 0usize;
            while i < len {
                let (ch, s, e) = normalized[i];
                if matches!(ch, ' ' | '\t' | '\n') {
                    // 检查是否为位于两个东亚宽字符之间的纯段断行（CSS Text 4：直接消去而非转空格）。
                    let prev_non_ws = out.last().copied().map(|(c, _, _)| c);
                    let mut j = i;
                    let mut saw_newline = false;
                    while j < len && matches!(normalized[j].0, ' ' | '\t' | '\n') {
                        if normalized[j].0 == '\n' {
                            saw_newline = true;
                        }
                        j += 1;
                    }
                    let next_non_ws = normalized.get(j).map(|&(c, _, _)| c);
                    let drop_cjk_break = saw_newline
                        && prev_non_ws.is_some_and(is_cjk_segment_break_elide)
                        && next_non_ws.is_some_and(is_cjk_segment_break_elide);
                    if !drop_cjk_break && !prev_space && !out.is_empty() && next_non_ws.is_some() {
                        out.push((' ', s, normalized[j - 1].2));
                        prev_space = true;
                    }
                    i = j;
                    continue;
                }
                out.push((ch, s, e));
                prev_space = false;
                i += 1;
            }
            out
        }
    }
}

#[inline]
fn is_cased_letter(ch: char) -> bool {
    CodePointSetData::new::<Cased>().contains(ch)
}

#[inline]
fn is_word_extend_or_format(ch: char) -> bool {
    matches!(
        CodePointMapData::<WordBreak>::new().get(ch),
        WordBreak::Extend | WordBreak::Format | WordBreak::ZWJ
    )
}

/// Unicode SpecialCasing `Final_Sigma` 上下文判定（Unicode Table 3-17）：
/// `Case_Ignorable*` 为占有匹配，且 `Cased` 与 `Case_Ignorable` 存在重叠（如 `U+0345` 与
/// `U+02B0`），因此必须先跳过全部 `Case_Ignorable` 字符，再仅对首个非 `Case_Ignorable`
/// 字符检验 `Cased`。由于 `'Σ'` 本身非 `Case_Ignorable`，相邻 `'Σ'` 立即截断扫描，总复杂度 O(N)。
fn has_cased_across_case_ignorable(
    phase1: &[(char, usize, usize)],
    idx: usize,
    forward: bool,
) -> bool {
    let cased = CodePointSetData::new::<Cased>();
    let ignorable = CodePointSetData::new::<CaseIgnorable>();
    let check = |c: char| -> Option<bool> {
        if ignorable.contains(c) {
            None
        } else {
            Some(cased.contains(c))
        }
    };
    if forward {
        for &(c, _, _) in &phase1[idx + 1..] {
            if let Some(res) = check(c) {
                return res;
            }
        }
    } else {
        for &(c, _, _) in phase1[..idx].iter().rev() {
            if let Some(res) = check(c) {
                return res;
            }
        }
    }
    false
}

/// UAX-29 WB4 词内上下文前瞻/回顾：跳过 `Extend | Format | ZWJ`（含全部组合附加符与 `\u{00AD}`），
/// 返回紧邻的有效字符，用于 `capitalize` 词内撇号判定。
fn adjacent_word_char_across_extend(
    phase1: &[(char, usize, usize)],
    idx: usize,
    forward: bool,
) -> Option<char> {
    if forward {
        phase1[idx + 1..]
            .iter()
            .map(|&(c, _, _)| c)
            .find(|&c| !is_word_extend_or_format(c))
    } else {
        phase1[..idx]
            .iter()
            .rev()
            .map(|&(c, _, _)| c)
            .find(|&c| !is_word_extend_or_format(c))
    }
}

/// 东亚宽字符（汉字/假名/全角标点，不含使用词间空格的韩文）之间的换行在
/// `white-space-collapse: collapse` 下消去不插入空格。
#[inline]
fn is_cjk_segment_break_elide(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF01..=0xFF60
            | 0x20000..=0x2FA1F
    )
}

/// CSS Text 3 `full-width` 映射（ASCII 可打印字符、空格 `U+3000` 与半角片假名含浊音/半浊音合成）。
fn to_full_width(ch: char, next: Option<char>) -> (char, bool) {
    if next == Some('\u{FF9E}') {
        let voiced = match ch {
            'ｶ' => Some('ガ'),
            'ｷ' => Some('ギ'),
            'ｸ' => Some('グ'),
            'ｹ' => Some('ゲ'),
            'ｺ' => Some('ゴ'),
            'ｻ' => Some('ザ'),
            'ｼ' => Some('ジ'),
            'ｽ' => Some('ズ'),
            'ｾ' => Some('ゼ'),
            'ｿ' => Some('ゾ'),
            'ﾀ' => Some('ダ'),
            'ﾁ' => Some('ヂ'),
            'ﾂ' => Some('ヅ'),
            'ﾃ' => Some('デ'),
            'ﾄ' => Some('ド'),
            'ﾊ' => Some('バ'),
            'ﾋ' => Some('ビ'),
            'ﾌ' => Some('ブ'),
            'ﾍ' => Some('ベ'),
            'ﾎ' => Some('ボ'),
            'ｳ' => Some('ヴ'),
            'ﾜ' => Some('ヷ'),
            'ｦ' => Some('ヺ'),
            _ => None,
        };
        if let Some(composed) = voiced {
            return (composed, true);
        }
    } else if next == Some('\u{FF9F}') {
        let semi_voiced = match ch {
            'ﾊ' => Some('パ'),
            'ﾋ' => Some('ピ'),
            'ﾌ' => Some('プ'),
            'ﾍ' => Some('ペ'),
            'ﾎ' => Some('ポ'),
            _ => None,
        };
        if let Some(composed) = semi_voiced {
            return (composed, true);
        }
    }
    let cp = ch as u32;
    let mapped = match cp {
        0x20 => '\u{3000}',
        0x21..=0x7E => char::from_u32(cp - 0x21 + 0xFF01).unwrap_or(ch),
        0xFF61 => '。',
        0xFF62 => '「',
        0xFF63 => '」',
        0xFF64 => '、',
        0xFF65 => '・',
        0xFF66 => 'ヲ',
        0xFF67 => 'ァ',
        0xFF68 => 'ィ',
        0xFF69 => 'ゥ',
        0xFF6A => 'ェ',
        0xFF6B => 'ォ',
        0xFF6C => 'ャ',
        0xFF6D => 'ュ',
        0xFF6E => 'ョ',
        0xFF6F => 'ッ',
        0xFF70 => 'ー',
        0xFF71 => 'ア',
        0xFF72 => 'イ',
        0xFF73 => 'ウ',
        0xFF74 => 'エ',
        0xFF75 => 'オ',
        0xFF76 => 'カ',
        0xFF77 => 'キ',
        0xFF78 => 'ク',
        0xFF79 => 'ケ',
        0xFF7A => 'コ',
        0xFF7B => 'サ',
        0xFF7C => 'シ',
        0xFF7D => 'ス',
        0xFF7E => 'セ',
        0xFF7F => 'ソ',
        0xFF80 => 'タ',
        0xFF81 => 'チ',
        0xFF82 => 'ツ',
        0xFF83 => 'テ',
        0xFF84 => 'ト',
        0xFF85 => 'ナ',
        0xFF86 => 'ニ',
        0xFF87 => 'ヌ',
        0xFF88 => 'ネ',
        0xFF89 => 'ノ',
        0xFF8A => 'ハ',
        0xFF8B => 'ヒ',
        0xFF8C => 'フ',
        0xFF8D => 'ヘ',
        0xFF8E => 'ホ',
        0xFF8F => 'マ',
        0xFF90 => 'ミ',
        0xFF91 => 'ム',
        0xFF92 => 'メ',
        0xFF93 => 'モ',
        0xFF94 => 'ヤ',
        0xFF95 => 'ユ',
        0xFF96 => 'ヨ',
        0xFF97 => 'ラ',
        0xFF98 => 'リ',
        0xFF99 => 'ル',
        0xFF9A => 'レ',
        0xFF9B => 'ロ',
        0xFF9C => 'ワ',
        0xFF9D => 'ン',
        0xFF9E => '゛',
        0xFF9F => '゜',
        _ => ch,
    };
    (mapped, false)
}

/// CSS Text 3 `full-size-kana` 小假名转全尺寸假名映射表。
fn to_full_size_kana(ch: char) -> char {
    match ch {
        // Hiragana
        'ぁ' => 'あ',
        'ぃ' => 'い',
        'ぅ' => 'う',
        'ぇ' => 'え',
        'ぉ' => 'お',
        'っ' => 'つ',
        'ゃ' => 'や',
        'ゅ' => 'ゆ',
        'ょ' => 'よ',
        'ゎ' => 'わ',
        'ゕ' => 'か',
        'ゖ' => 'け',
        // Katakana
        'ァ' => 'ア',
        'ィ' => 'イ',
        'ゥ' => 'ウ',
        'ェ' => 'エ',
        'ォ' => 'オ',
        'ッ' => 'ツ',
        'ャ' => 'ヤ',
        'ュ' => 'ユ',
        'ョ' => 'ヨ',
        'ヮ' => 'ワ',
        'ヵ' => 'カ',
        'ヶ' => 'ケ',
        // Katakana Phonetic Extensions
        'ㇰ' => 'ク',
        'ㇱ' => 'シ',
        'ㇲ' => 'ス',
        'ㇳ' => 'ト',
        'ㇴ' => 'ヌ',
        'ㇵ' => 'ハ',
        'ㇶ' => 'ヒ',
        'ㇷ' => 'フ',
        'ㇸ' => 'ヘ',
        'ㇹ' => 'ホ',
        'ㇺ' => 'ム',
        'ㇻ' => 'ラ',
        'ㇼ' => 'リ',
        'ㇽ' => 'ル',
        'ㇾ' => 'レ',
        'ㇿ' => 'ロ',
        // Halfwidth small Katakana
        'ｧ' => 'ｱ',
        'ｨ' => 'ｲ',
        'ｩ' => 'ｳ',
        'ｪ' => 'ｴ',
        'ｫ' => 'ｵ',
        'ｯ' => 'ﾂ',
        'ｬ' => 'ﾔ',
        'ｭ' => 'ﾕ',
        'ｮ' => 'ﾖ',
        other => other,
    }
}

/// 返回 `text` 中最后一个非空白且非制表位占位符（`U+FFFC`）字符之后的 UTF-8 字节偏移（单趟 O(N)）。
#[inline]
pub(crate) fn last_visible_byte(text: &str) -> usize {
    text.trim_end_matches(|c: char| c.is_whitespace() || c == '\u{FFFC}')
        .len()
}

pub(crate) fn byte_of_char(text: &str, char_offset: usize) -> usize {
    text.char_indices()
        .nth(char_offset)
        .map_or(text.len(), |(byte, _)| byte)
}

pub(crate) fn floor_char_boundary(text: &str, byte: usize) -> usize {
    let mut b = byte.min(text.len());
    while b > 0 && !text.is_char_boundary(b) {
        b -= 1;
    }
    b
}
