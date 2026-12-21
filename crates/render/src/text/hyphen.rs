//! CSS Text 3 断词连字符引擎（`hyphens: none | manual | auto`）。
//!
//! 职责边界：
//! - 公开可插拔的 [`HyphenationProvider`] trait，经 [`crate::TextAssets::with_hyphenation_provider`]
//!   注入自定义多语种词典，未注入时默认启用内置零 `unsafe` 纯 Rust 英文 Knuth-Liang 规则引擎；
//! - 不受支持的脚本（如中日韩、阿拉伯文等）诚实返回空断点表，按 CSS Text 3 规则优雅退化至 `manual`；
//! - 实际断行处若命中连字符断点，在行尾插入可见连字符 `'-'` 并同步更新 [`super::transform::SourceMap`]，
//!   使未断行处保持零宽度不可见，且光标、选区与 UIA 偏移始终无损对齐源文本。

use std::sync::OnceLock;

/// 应用可插拔的自动断词连字符（`hyphens: auto`）断点提供器。
///
/// 给定单个不含空白的词切片，返回允许插入连字符的合法 UTF-8 字节偏移（严格位于 `0..word.len()`
/// 且落在字符边界上）。返回空列表表示该词不自动断词，按 CSS Text 3 规则退化为仅响应手动软连字符。
pub trait HyphenationProvider: Send + Sync {
    /// 返回 `word` 内所有合法的自动断词 UTF-8 字节偏移（升序、去重）。
    fn hyphen_points(&self, word: &str) -> Vec<usize>;
}

/// 在整段显示文本中收集全部自动断词 UTF-8 字节偏移（逐词调用自定义或内置 Liang 引擎）。
pub(crate) fn collect_auto_hyphen_points(
    display: &str,
    provider: Option<&dyn HyphenationProvider>,
) -> Vec<usize> {
    let mut out = Vec::new();
    let mut word_start: Option<usize> = None;

    let flush_word = |start: usize, end: usize, out: &mut Vec<usize>| {
        let word = &display[start..end];
        let pts = match provider {
            Some(custom) => custom.hyphen_points(word),
            None => default_english_engine().hyphen_points(word),
        };
        for rel in pts {
            if rel > 0 && rel < word.len() && word.is_char_boundary(rel) {
                out.push(start + rel);
            }
        }
    };

    for (byte_idx, ch) in display.char_indices() {
        if ch.is_alphabetic() {
            if word_start.is_none() {
                word_start = Some(byte_idx);
            }
        } else if let Some(start) = word_start.take() {
            flush_word(start, byte_idx, &mut out);
        }
    }
    if let Some(start) = word_start {
        flush_word(start, display.len(), &mut out);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// 在已选定的断词字节偏移处插入行尾连字符 `'-'`，返回新显示文本与 `(旧字节偏移, 插入字节数)` 列表。
pub(crate) fn insert_visible_hyphens(
    display: &str,
    break_bytes: &[usize],
) -> (String, Vec<(usize, usize)>) {
    if break_bytes.is_empty() {
        return (display.to_owned(), Vec::new());
    }
    let mut out = String::with_capacity(display.len() + break_bytes.len());
    let mut insertions = Vec::with_capacity(break_bytes.len());
    let mut cursor = 0usize;
    for &pos in break_bytes {
        if pos <= cursor || pos >= display.len() || !display.is_char_boundary(pos) {
            continue;
        }
        out.push_str(&display[cursor..pos]);
        out.push('-');
        insertions.push((pos, 1));
        cursor = pos;
    }
    out.push_str(&display[cursor..]);
    (out, insertions)
}

/// 单条编译后的 Liang 模式：`(纯字母键, (字符偏移, 优先级数字) 列表)`。
type LiangPattern = (Box<str>, Box<[(u8, u8)]>);

/// 紧凑纯 Rust Knuth-Liang 英文断词引擎（零外部依赖、零 `unsafe`）。
///
/// 采用标准 Liang 优先级模式表：将小写英文词包裹为 `.word.`，匹配全部前缀/词中/后缀模式并取
/// 各位点最大优先级数字；仅保留满足 `left_min >= 2`、`right_min >= 3` 且优先级为奇数的内部断词位。
struct LiangEngine {
    /// 按纯字母键排序的模式表。
    patterns: Vec<LiangPattern>,
}

const LEFT_MIN: usize = 2;
const RIGHT_MIN: usize = 3;
const MIN_WORD_LEN: usize = LEFT_MIN + RIGHT_MIN;

impl LiangEngine {
    fn compile(raw_text: &str) -> Self {
        let mut patterns: Vec<LiangPattern> = Vec::new();
        for line in raw_text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            for raw in line.split_whitespace() {
                let mut key = String::with_capacity(raw.len());
                let mut weights: Vec<(u8, u8)> = Vec::new();
                for b in raw.bytes() {
                    if b.is_ascii_digit() {
                        weights.push((key.len() as u8, b - b'0'));
                    } else {
                        key.push(b as char);
                    }
                }
                if !key.is_empty() && !weights.is_empty() {
                    patterns.push((key.into_boxed_str(), weights.into_boxed_slice()));
                }
            }
        }
        patterns.sort_unstable_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
        Self { patterns }
    }

    fn hyphen_points(&self, word: &str) -> Vec<usize> {
        // 仅对纯 ASCII 英文字母词生效；其他脚本（CJK/阿拉伯/西里尔等）返回空表优雅回退至 `manual`。
        if word.len() < MIN_WORD_LEN || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Vec::new();
        }
        let n = word.len();
        let mut wrapped = Vec::with_capacity(n + 2);
        wrapped.push(b'.');
        for b in word.bytes() {
            wrapped.push(b.to_ascii_lowercase());
        }
        wrapped.push(b'.');
        let wrapped_str = std::str::from_utf8(&wrapped).unwrap_or("");
        let mut scores = vec![0u8; wrapped.len() + 1];

        for start in 0..wrapped_str.len() {
            let suffix = &wrapped_str[start..];
            // 利用有序模式表做前缀二分：只扫描与 `suffix` 共享首字节的区间，避免全表线性扫描。
            let first = suffix.as_bytes()[0];
            let mut lo = self
                .patterns
                .partition_point(|(k, _)| k.as_bytes()[0] < first);
            while lo < self.patterns.len() {
                let (ref key, ref weights) = self.patterns[lo];
                let kb = key.as_bytes();
                if kb[0] != first {
                    break;
                }
                if suffix.starts_with(key.as_ref()) {
                    for &(off, digit) in weights.iter() {
                        let slot = start + usize::from(off);
                        if slot < scores.len() && digit > scores[slot] {
                            scores[slot] = digit;
                        }
                    }
                } else if kb > suffix.as_bytes() {
                    break;
                }
                lo += 1;
            }
        }

        // `wrapped` 下标 1..=n 对应 `word` 下标 0..n，因此 `scores[1 + i]` 对应 `word` 字节偏移 `i`。
        let mut points = Vec::new();
        for i in LEFT_MIN..=(n - RIGHT_MIN) {
            if scores[1 + i] % 2 == 1 {
                points.push(i);
            }
        }
        points
    }
}

fn default_english_engine() -> &'static LiangEngine {
    static ENGINE: OnceLock<LiangEngine> = OnceLock::new();
    ENGINE.get_or_init(|| LiangEngine::compile(include_str!("en_us_patterns.txt")))
}
