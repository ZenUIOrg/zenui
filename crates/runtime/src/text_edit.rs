//! 平台无关的文本编辑归约。
//!
//! 输入是一次编辑前的字符偏移、本地 selection 与当前文本；输出是替换后的文本和
//! 新的 caret。偏移始终以字符计并夹取到文本长度，因此不会切开 UTF-8 编码。

/// 一个已挂载文本输入的编辑配置。
///
/// `multiline` 决定换行是否是可插入字符；`max_length` 按字符（不是 UTF-16
/// code unit 或字节）限制本地编辑后的长度，裁剪只发生在 grapheme 边界；
/// `read_only` 只阻止本地编辑，程序化整体替换、撤销/重做与历史恢复不受影响。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct EditorConfig {
    pub(crate) multiline: bool,
    pub(crate) max_length: Option<usize>,
    pub(crate) read_only: bool,
}

impl EditorConfig {
    /// 这个配置是否允许产生 `on:input` 的本地编辑。
    pub(crate) const fn editable(self) -> bool {
        !self.read_only
    }
}

/// 一次空编辑之外的文本修改。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Edit<'a> {
    Insert(&'a str),
    /// 整体替换已提交值；caret 落在新值末尾。
    Replace(&'a str),
    Backspace,
    DeleteForward,
    /// 删除一段字符区间（词级删除）；端点按字符夹取。
    DeleteRange(usize, usize),
}

/// 一次 grapheme 边界；字符偏移，半开区间。
type Grapheme = (usize, usize);

/// 值文本的 grapheme 边界，按字符偏移给出。
fn graphemes(value: &str) -> Vec<Grapheme> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut ranges = Vec::new();
    let mut start = 0;
    for grapheme in value.graphemes(true) {
        let end = start + grapheme.chars().count();
        ranges.push((start, end));
        start = end;
    }
    ranges
}

/// `offset` 之前最近的 grapheme 起点；没有更早的边界时返回原本位置。
pub(crate) fn grapheme_before(value: &str, offset: usize) -> usize {
    let offset = offset.min(value.chars().count());
    graphemes(value)
        .into_iter()
        .map(|(start, _)| start)
        .take_while(|start| *start < offset)
        .last()
        .unwrap_or(offset)
}

/// `offset` 之后最近的 grapheme 终点；没有更晚的边界时返回文本长度。
pub(crate) fn grapheme_after(value: &str, offset: usize) -> usize {
    let length = value.chars().count();
    let offset = offset.min(length);
    graphemes(value)
        .into_iter()
        .map(|(_, end)| end)
        .find(|end| *end > offset)
        .unwrap_or(length)
}

/// 删除 caret 前一个 grapheme 的区间；caret 在区间内部时删除整个区间。
///
/// 偏移始终按字符计；代理对、组合字符与 ZWJ emoji 不会被拆开。
fn grapheme_delete_before(value: &str, offset: usize) -> Option<Grapheme> {
    let offset = offset.min(value.chars().count());
    if offset == 0 {
        return None;
    }
    let ranges = graphemes(value);
    if let Some((start, end)) = ranges
        .iter()
        .rev()
        .find(|(start, end)| *start < offset && offset <= *end)
    {
        return Some((*start, *end));
    }
    ranges.iter().rev().find(|(_, end)| *end <= offset).copied()
}

/// 删除 caret 后一个 grapheme 的区间；caret 在区间内部时删除整个区间。
fn grapheme_delete_after(value: &str, offset: usize) -> Option<Grapheme> {
    let length = value.chars().count();
    let offset = offset.min(length);
    if offset >= length {
        return None;
    }
    let ranges = graphemes(value);
    ranges
        .into_iter()
        .find(|(start, end)| *start <= offset && offset < *end)
}

/// caret / selection 的移动；不改变文本。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Movement {
    Caret(usize),
    Selection(usize, usize),
    SelectAll,
}

/// 一次会改变文本的编辑结果。
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct EditOutcome {
    pub(crate) value: String,
    pub(crate) caret: usize,
}

/// 把两个字符偏移归一化并夹取到 `length`。
pub(crate) fn normalized_range(first: usize, second: usize, length: usize) -> (usize, usize) {
    let low = first.min(second).min(length);
    let high = first.max(second).min(length);
    (low, high)
}

/// 用 `insert` 替换 `[start, end)`；返回新文本与新 caret。
pub(crate) fn replace_range(
    value: &str,
    start: usize,
    end: usize,
    insert: &str,
) -> (String, usize) {
    let length = value.chars().count();
    let (start, end) = normalized_range(start, end, length);
    let mut result: String = value.chars().take(start).collect();
    result.push_str(insert);
    result.extend(value.chars().skip(end));
    (result, start + insert.chars().count())
}

/// 把一次移动归一化为 `(start, end)`；caret 落在 active end。
pub(crate) fn movement_range(length: usize, movement: Movement) -> (usize, usize) {
    match movement {
        Movement::Caret(offset) => {
            let offset = offset.min(length);
            (offset, offset)
        }
        Movement::Selection(first, second) => normalized_range(first, second, length),
        Movement::SelectAll => (0, length),
    }
}

/// 归一化并夹取当前选择；没有 selection 时候选区间折叠在 caret。
pub(crate) fn selected_range(
    caret: usize,
    selection: Option<(usize, usize)>,
    length: usize,
) -> (usize, usize) {
    match selection {
        Some((first, second)) => normalized_range(first, second, length),
        None => movement_range(length, Movement::Caret(caret)),
    }
}

/// 把插入文本归一为编辑器接受的换行形式。
///
/// CRLF 与孤立 CR 都变成 LF；单行编辑器丢弃换行，因为换行只能来自粘贴或
/// 组合提交，不能从本编辑器产生。
pub(crate) fn normalized_insert(text: &str, multiline: bool) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(scalar) = chars.next() {
        match scalar {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if multiline {
                    result.push('\n');
                }
            }
            '\n' => {
                if multiline {
                    result.push('\n');
                }
            }
            _ => result.push(scalar),
        }
    }
    result
}

/// 让插入文本落在 `max_length` 之内；`base` 是这次编辑之后保留的字符数。
///
/// 上限只限制增长：删除、替换选区与已有的超限外部值都不会被拒绝。
/// 裁剪停在 grapheme 边界：代理对、组合字符与 ZWJ emoji 不会因为差一个
/// 字符槽位而被拆成半个字形；放不下的整段组合直接丢弃。
fn capped_insert(insert: String, base: usize, max_length: Option<usize>) -> String {
    use unicode_segmentation::UnicodeSegmentation;

    let Some(max_length) = max_length else {
        return insert;
    };
    let allowed = max_length.saturating_sub(base);
    if insert.chars().count() <= allowed {
        return insert;
    }
    let mut kept = String::new();
    let mut count = 0;
    for grapheme in insert.graphemes(true) {
        let width = grapheme.chars().count();
        if count + width > allowed {
            break;
        }
        count += width;
        kept.push_str(grapheme);
    }
    kept
}

/// 应用一次编辑；没有可删除/插入的内容或配置只读时返回 `None`，不产生
/// `on:input`。
pub(crate) fn apply(
    value: &str,
    caret: usize,
    selection: Option<(usize, usize)>,
    edit: Edit<'_>,
    config: EditorConfig,
) -> Option<EditOutcome> {
    if !config.editable() {
        return None;
    }
    let length = value.chars().count();
    let (start, end) = selected_range(caret, selection, length);
    match edit {
        Edit::Insert(insert) => {
            let insert = normalized_insert(insert, config.multiline);
            let insert = capped_insert(insert, length - (end - start), config.max_length);
            if start == end && insert.is_empty() {
                return None;
            }
            let (value, caret) = replace_range(value, start, end, &insert);
            Some(EditOutcome { value, caret })
        }
        Edit::Replace(replacement) => {
            let replacement = normalized_insert(replacement, config.multiline);
            let replacement = capped_insert(replacement, 0, config.max_length);
            if value == replacement {
                return None;
            }
            let caret = replacement.chars().count();
            Some(EditOutcome {
                value: replacement,
                caret,
            })
        }
        Edit::Backspace => {
            let (start, end) = if start != end {
                (start, end)
            } else {
                grapheme_delete_before(value, start)?
            };
            let (value, caret) = replace_range(value, start, end, "");
            Some(EditOutcome { value, caret })
        }
        Edit::DeleteForward => {
            let (start, end) = if start != end {
                (start, end)
            } else {
                grapheme_delete_after(value, start)?
            };
            let (value, caret) = replace_range(value, start, end, "");
            Some(EditOutcome { value, caret })
        }
        Edit::DeleteRange(range_start, range_end) => {
            let (range_start, range_end) = normalized_range(range_start, range_end, length);
            if range_start == range_end {
                return None;
            }
            let (value, caret) = replace_range(value, range_start, range_end, "");
            Some(EditOutcome { value, caret })
        }
    }
}

/// 组合提交的替换：与本地插入共用换行归一与最大长度裁剪。
///
/// `start`/`end` 是本次组合替换的字符区间；返回新文本与新 caret。
pub(crate) fn apply_composition(
    value: &str,
    start: usize,
    end: usize,
    text: &str,
    config: EditorConfig,
) -> (String, usize) {
    let length = value.chars().count();
    let (start, end) = normalized_range(start, end, length);
    let text = normalized_insert(text, config.multiline);
    let text = capped_insert(text, length - (end - start), config.max_length);
    replace_range(value, start, end, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(
        value: &str,
        caret: usize,
        selection: Option<(usize, usize)>,
        edit: Edit<'_>,
    ) -> Option<EditOutcome> {
        apply(value, caret, selection, edit, EditorConfig::default())
    }

    fn multiline() -> EditorConfig {
        EditorConfig {
            multiline: true,
            ..EditorConfig::default()
        }
    }

    #[test]
    fn insert_replaces_the_selection_and_clamps_offsets() {
        assert_eq!(
            edit("abcd", 2, Some((1, 3)), Edit::Insert("XY")),
            Some(EditOutcome {
                value: String::from("aXYd"),
                caret: 3
            })
        );
        assert_eq!(
            edit("abcd", 99, None, Edit::Insert("!")),
            Some(EditOutcome {
                value: String::from("abcd!"),
                caret: 5
            })
        );
        assert_eq!(edit("abcd", 2, None, Edit::Insert("")), None);
    }

    #[test]
    fn replace_ignores_the_selection_and_moves_the_caret_to_the_end() {
        assert_eq!(
            edit("abcd", 1, Some((2, 3)), Edit::Replace("新值")),
            Some(EditOutcome {
                value: String::from("新值"),
                caret: 2
            })
        );
        assert_eq!(edit("same", 4, None, Edit::Replace("same")), None);
    }

    #[test]
    fn backspace_and_delete_forward_stop_at_the_edges() {
        assert_eq!(
            edit("abcd", 2, None, Edit::Backspace),
            Some(EditOutcome {
                value: String::from("acd"),
                caret: 1
            })
        );
        assert_eq!(edit("abcd", 0, None, Edit::Backspace), None);
        assert_eq!(
            edit("abcd", 1, None, Edit::DeleteForward),
            Some(EditOutcome {
                value: String::from("acd"),
                caret: 1
            })
        );
        assert_eq!(edit("abcd", 4, None, Edit::DeleteForward), None);
        assert_eq!(
            edit("abcd", 1, Some((1, 3)), Edit::DeleteForward),
            Some(EditOutcome {
                value: String::from("ad"),
                caret: 1
            })
        );
    }

    #[test]
    fn movement_normalizes_and_clamps_ranges() {
        assert_eq!(movement_range(4, Movement::Caret(9)), (4, 4));
        assert_eq!(movement_range(4, Movement::Selection(3, 1)), (1, 3));
        assert_eq!(movement_range(4, Movement::Selection(1, 9)), (1, 4));
        assert_eq!(movement_range(4, Movement::SelectAll), (0, 4));
    }

    #[test]
    fn cjk_values_are_edited_at_character_boundaries() {
        assert_eq!(
            edit("你好世界", 2, None, Edit::Backspace),
            Some(EditOutcome {
                value: String::from("你世界"),
                caret: 1
            })
        );
        assert_eq!(
            edit("你世界", 1, None, Edit::Insert("🙂")),
            Some(EditOutcome {
                value: String::from("你🙂世界"),
                caret: 2
            })
        );
    }

    #[test]
    fn single_line_editors_strip_inserted_newlines() {
        assert_eq!(
            normalized_insert("a\r\nb", false),
            "ab",
            "CRLF becomes a dropped newline"
        );
        assert_eq!(normalized_insert("a\rb", false), "ab");
        assert_eq!(normalized_insert("a\nb", false), "ab");
        assert_eq!(normalized_insert("a\r\nb\rc\n", true), "a\nb\nc\n");
        assert_eq!(
            apply("ab", 1, None, Edit::Insert("x\ny"), EditorConfig::default()),
            Some(EditOutcome {
                value: String::from("axyb"),
                caret: 3
            })
        );
        assert_eq!(
            apply("ab", 1, None, Edit::Insert("x\ny"), multiline()),
            Some(EditOutcome {
                value: String::from("ax\nyb"),
                caret: 4
            })
        );
    }

    #[test]
    fn max_length_caps_only_growth_and_counts_characters() {
        let config = EditorConfig {
            max_length: Some(4),
            ..EditorConfig::default()
        };
        assert_eq!(
            apply("abc", 3, None, Edit::Insert("de"), config),
            Some(EditOutcome {
                value: String::from("abcd"),
                caret: 4
            }),
            "the insertion is cut at the limit"
        );
        assert_eq!(
            apply("abcd", 4, None, Edit::Insert("e"), config),
            None,
            "a full value rejects further insertion"
        );
        assert_eq!(
            apply("abcd", 2, Some((1, 3)), Edit::Insert("🙂🙂"), config),
            Some(EditOutcome {
                value: String::from("a🙂🙂d"),
                caret: 3
            }),
            "replacing a selection leaves room and counts one scalar per character"
        );
        assert_eq!(
            apply("abcdef", 0, Some((0, 6)), Edit::Insert(""), config),
            Some(EditOutcome {
                value: String::new(),
                caret: 0
            }),
            "deleting a selection is always allowed"
        );
        assert_eq!(
            apply("abcdef", 3, None, Edit::Backspace, config),
            Some(EditOutcome {
                value: String::from("abdef"),
                caret: 2
            }),
            "deletion still works while the value is over the limit"
        );
        assert_eq!(
            apply("abc", 3, None, Edit::Replace("abcdef"), config),
            Some(EditOutcome {
                value: String::from("abcd"),
                caret: 4
            }),
            "whole-value replacement is cut too"
        );
    }

    #[test]
    fn zero_max_length_blocks_growth_but_allows_deletion() {
        let config = EditorConfig {
            max_length: Some(0),
            ..EditorConfig::default()
        };
        assert_eq!(apply("", 0, None, Edit::Insert("a"), config), None);
        assert_eq!(
            apply("a", 1, None, Edit::Backspace, config),
            Some(EditOutcome {
                value: String::new(),
                caret: 0
            })
        );
    }

    #[test]
    fn read_only_configuration_rejects_local_edits() {
        let config = EditorConfig {
            read_only: true,
            ..EditorConfig::default()
        };
        for edit in [
            Edit::Insert("a"),
            Edit::Replace("b"),
            Edit::Backspace,
            Edit::DeleteForward,
        ] {
            assert_eq!(apply("abc", 1, None, edit, config), None, "{edit:?}");
            assert_eq!(
                apply("abc", 0, Some((0, 2)), edit, config),
                None,
                "a selection replacement is still an edit"
            );
        }
    }

    #[test]
    fn max_length_never_splits_a_grapheme_cluster() {
        let one = EditorConfig {
            max_length: Some(1),
            ..EditorConfig::default()
        };
        // "a" + 组合尖音符是一个 grapheme、两个字符：放不进一个槽位时整段
        // 拒绝，而不是留下一个视觉上不同的裸 "a"。
        assert_eq!(apply("", 0, None, Edit::Insert("a\u{0301}"), one), None);
        assert_eq!(
            apply("x", 1, None, Edit::Insert("a\u{0301}"), one),
            None,
            "已有的前缀不改变 grapheme 的取舍"
        );
        let two = EditorConfig {
            max_length: Some(2),
            ..EditorConfig::default()
        };
        assert_eq!(
            apply("", 0, None, Edit::Insert("a\u{0301}"), two),
            Some(EditOutcome {
                value: String::from("a\u{0301}"),
                caret: 2,
            })
        );
        // ZWJ 家庭 emoji 是一个 grapheme、五个字符。
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let four = EditorConfig {
            max_length: Some(4),
            ..EditorConfig::default()
        };
        assert_eq!(apply("", 0, None, Edit::Insert(family), four), None);
        assert_eq!(
            apply_composition("", 0, 0, family, four),
            (String::new(), 0),
            "组合提交使用同一条 grapheme 安全的上限"
        );
    }

    #[test]
    fn composition_commit_shares_line_normalization_and_the_limit() {
        let config = EditorConfig {
            max_length: Some(5),
            multiline: true,
            ..EditorConfig::default()
        };
        assert_eq!(
            apply_composition("abcd", 1, 3, "X\r\nY", config),
            (String::from("aX\nYd"), 4)
        );
        assert_eq!(
            apply_composition("abcd", 1, 3, "12345", config),
            (String::from("a123d"), 4),
            "the commit keeps at most max_length minus the kept prefix"
        );
        assert_eq!(
            apply_composition("ab", 1, 1, "x\ny", EditorConfig::default()),
            (String::from("axyb"), 3),
            "a single-line input drops the committed newline"
        );
    }
}
