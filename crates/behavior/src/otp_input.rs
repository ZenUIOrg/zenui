//! 一次性验证码（OTP）输入行为：槽位选区、字符过滤、整码粘贴与完成回调。
//!
//! 对齐 UI SDK `components/otp-input/otp-input-model.ts`：
//! - 维护固定长度验证码的字符列表与当前槽位选区；
//! - 字符过滤支持 `Digits`、`Letters`、`Alphanumeric` 与自定义谓词；
//! - 粘贴时规范化全角 ASCII（如 `１２３`）及各语种十进制数字（如阿拉伯-印地数字
//!   `٤٨٢`），自动剥离空格与各类连字符；含不合法字符的整段文本（例如
//!   `"Your code is 123456"`）整体忽略而不做半残粘贴；
//! - 方向键（含 RTL 互换）、Home、End、Backspace、Delete 与槽位点击按单槽位
//!   选区规则推进；填满全部槽位时回报一次 `completed`。

use zenui_view::Key;

use crate::kernel::change::{ChangeDetails, ChangeReason, ChangeSource};

/// 验证码允许输入的字符规则。
#[derive(Clone, Copy)]
pub enum OtpPattern {
    /// 仅 ASCII 数字 `0..=9`。
    Digits,
    /// 仅 ASCII 字母 `A..=Z` / `a..=z`。
    Letters,
    /// ASCII 字母与数字。
    Alphanumeric,
    /// 自定义单字符谓词。
    Custom(fn(char) -> bool),
}

impl std::fmt::Debug for OtpPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Digits => f.write_str("Digits"),
            Self::Letters => f.write_str("Letters"),
            Self::Alphanumeric => f.write_str("Alphanumeric"),
            Self::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

impl OtpPattern {
    /// 单个字符是否满足模式。
    pub fn matches_char(self, ch: char) -> bool {
        match self {
            Self::Digits => ch.is_ascii_digit(),
            Self::Letters => ch.is_ascii_alphabetic(),
            Self::Alphanumeric => ch.is_ascii_alphanumeric(),
            Self::Custom(predicate) => predicate(ch),
        }
    }

    /// 字符串中每个字符是否均满足模式。
    pub fn matches_str(self, text: &str) -> bool {
        text.chars().all(|ch| self.matches_char(ch))
    }
}

/// 槽位选区范围（按字符下标计数，半开区间 `[start, end)`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct OtpSelection {
    /// 起始槽位下标。
    pub start: usize,
    /// 结束槽位下标（等于 `start` 时表示插入光标落在末尾空槽位）。
    pub end: usize,
}

/// 供视图层渲染的单个 OTP 槽位快照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtpSlot {
    /// 槽位内字符；为空槽位时为 `None`。
    pub ch: Option<char>,
    /// 该槽位当前是否处于激活（接收下一次输入）状态。
    pub active: bool,
    /// 该槽位是否应绘制假光标（已聚焦、激活且为空）。
    pub has_fake_caret: bool,
}

/// OTP 行为配置。
#[derive(Clone, Copy, Debug)]
pub struct OtpConfig {
    /// 槽位数量（最小夹紧到 1）。
    pub length: usize,
    /// 字符校验模式。
    pub pattern: OtpPattern,
    /// 是否禁用。
    pub disabled: bool,
    /// 是否只读。
    pub read_only: bool,
}

impl Default for OtpConfig {
    fn default() -> Self {
        Self {
            length: 6,
            pattern: OtpPattern::Digits,
            disabled: false,
            read_only: false,
        }
    }
}

/// 一次验证码值变化。
#[derive(Clone, Debug)]
pub struct OtpValueChange {
    /// 更新后的完整验证码字符串。
    pub value: String,
    /// 变更原因与来源。
    pub details: ChangeDetails,
}

/// OTP 单次交互输出。
#[derive(Clone, Debug, Default)]
pub struct OtpOutcome {
    /// 若值变化，返回新值与详情。
    pub value_change: Option<OtpValueChange>,
    /// 若本次操作使验证码首次填满至 `length`，返回完整验证码。
    pub completed: Option<String>,
    /// 操作后的槽位选区。
    pub selection: OtpSelection,
}

/// 确定性 OTP 输入状态机。
#[derive(Clone, Debug)]
pub struct OtpModel {
    length: usize,
    pattern: OtpPattern,
    disabled: bool,
    read_only: bool,
    chars: Vec<char>,
    focused: bool,
    selection: OtpSelection,
}

impl OtpModel {
    /// 按配置新建空 OTP 状态机。
    pub fn new(config: OtpConfig) -> Self {
        let length = config.length.max(1);
        Self {
            length,
            pattern: config.pattern,
            disabled: config.disabled,
            read_only: config.read_only,
            chars: Vec::with_capacity(length),
            focused: false,
            selection: OtpSelection { start: 0, end: 0 },
        }
    }

    /// 槽位总数。
    pub const fn length(&self) -> usize {
        self.length
    }

    /// 当前完整验证码字符串。
    pub fn value(&self) -> String {
        self.chars.iter().collect()
    }

    /// 当前已输入字符数。
    pub fn len(&self) -> usize {
        self.chars.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    /// 是否已填满全部槽位。
    pub fn is_complete(&self) -> bool {
        self.chars.len() == self.length
    }

    /// 当前选区。
    pub const fn selection(&self) -> OtpSelection {
        self.selection
    }

    /// 是否处于聚焦状态。
    pub const fn is_focused(&self) -> bool {
        self.focused
    }

    /// 导出每个槽位的视图快照。
    pub fn slots(&self) -> Vec<OtpSlot> {
        let active_index = if !self.focused {
            None
        } else if self.selection.start < self.length {
            Some(self.selection.start)
        } else {
            Some(self.length - 1)
        };
        (0..self.length)
            .map(|idx| {
                let ch = self.chars.get(idx).copied();
                let active = active_index == Some(idx);
                OtpSlot {
                    ch,
                    active,
                    has_fake_caret: active && ch.is_none(),
                }
            })
            .collect()
    }

    /// 聚焦到末尾空槽位（已满则选中最后一个槽位）。
    pub fn focus(&mut self) -> OtpSelection {
        self.focused = true;
        self.selection = focus_selection(self.chars.len(), self.length);
        self.selection
    }

    /// 失焦。
    pub fn blur(&mut self) {
        self.focused = false;
    }

    /// 点击某个槽位：选中该槽位字符，若超出已填长度则落到首个空槽位。
    pub fn press_slot(&mut self, index: usize) -> OtpSelection {
        self.focused = true;
        self.selection = if index >= self.chars.len() {
            focus_selection(self.chars.len(), self.length)
        } else {
            OtpSelection {
                start: index,
                end: index + 1,
            }
        };
        self.selection
    }

    /// 方向键、Home 与 End 移动槽位选区（支持 RTL 左右互换）。
    pub fn key_navigate(&mut self, key: Key, rtl: bool) -> Option<OtpSelection> {
        let forward = if rtl { Key::ArrowLeft } else { Key::ArrowRight };
        let backward = if rtl { Key::ArrowRight } else { Key::ArrowLeft };
        let end = focus_selection(self.chars.len(), self.length);
        let len = self.chars.len();
        let next = match key {
            Key::Home => {
                if len > 0 {
                    OtpSelection { start: 0, end: 1 }
                } else {
                    end
                }
            }
            Key::End => end,
            k if k == backward => {
                let step = usize::from(
                    self.selection.start == self.selection.end
                        || self.selection.end.saturating_sub(self.selection.start) == 1,
                );
                let idx = self.selection.start.saturating_sub(step);
                if len > 0 {
                    OtpSelection {
                        start: idx,
                        end: idx + 1,
                    }
                } else {
                    end
                }
            }
            k if k == forward => {
                let idx = if self.selection.start == self.selection.end {
                    self.selection.start
                } else {
                    self.selection.start + 1
                };
                if idx < len {
                    OtpSelection {
                        start: idx,
                        end: idx + 1,
                    }
                } else {
                    end
                }
            }
            _ => return None,
        };
        self.selection = next;
        Some(next)
    }

    /// 输入单个字符或短片段（例如输入法提交）。
    pub fn input(&mut self, text: &str, source: ChangeSource) -> OtpOutcome {
        if self.disabled || self.read_only {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        }
        let Some(cleaned) = sanitize_code(text, self.pattern) else {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        };
        self.apply_insert(&cleaned, ChangeReason::InputChange, source)
    }

    /// 粘贴文本：自动规范化全角/跨语种数字并剥离空格与连字符；含非法字符则整体拒绝。
    pub fn paste(&mut self, text: &str, source: ChangeSource) -> OtpOutcome {
        if self.disabled || self.read_only {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        }
        let Some(cleaned) = sanitize_code(text, self.pattern) else {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        };
        self.apply_insert(&cleaned, ChangeReason::Paste, source)
    }

    /// Backspace：删除当前选中槽位，若光标位于空槽位则回退并删除前一槽位。
    pub fn backspace(&mut self, source: ChangeSource) -> OtpOutcome {
        if self.disabled || self.read_only || self.chars.is_empty() {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        }
        let mut next = self.chars.clone();
        let next_caret = if self.selection.start < self.selection.end {
            let start = self.selection.start.min(next.len());
            let end = self.selection.end.min(next.len());
            next.drain(start..end);
            start
        } else if self.selection.start > 0 {
            let remove_at = (self.selection.start - 1).min(next.len() - 1);
            next.remove(remove_at);
            remove_at
        } else {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        };
        self.commit_chars(next, next_caret, ChangeReason::InputChange, source)
    }

    /// Delete：删除当前选中槽位。
    pub fn delete(&mut self, source: ChangeSource) -> OtpOutcome {
        if self.disabled || self.read_only || self.chars.is_empty() {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        }
        let start = self.selection.start.min(self.chars.len());
        let end = if self.selection.end > start {
            self.selection.end.min(self.chars.len())
        } else if start < self.chars.len() {
            start + 1
        } else {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        };
        let mut next = self.chars.clone();
        next.drain(start..end);
        self.commit_chars(next, start, ChangeReason::InputChange, source)
    }

    /// 清空全部槽位。
    pub fn clear(&mut self, reason: ChangeReason, source: ChangeSource) -> OtpOutcome {
        if (self.disabled || self.read_only) && reason != ChangeReason::Imperative {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        }
        if self.chars.is_empty() {
            return OtpOutcome {
                selection: self.selection,
                ..Default::default()
            };
        }
        self.commit_chars(Vec::new(), 0, reason, source)
    }

    /// 受控同步外部值；不合法字符会被拒绝，保持当前状态。
    pub fn sync_value(&mut self, value: &str) -> bool {
        let chars: Vec<char> = value.chars().collect();
        if chars.len() > self.length || !self.pattern.matches_str(value) {
            return false;
        }
        self.chars = chars;
        self.selection = focus_selection(self.chars.len(), self.length);
        true
    }

    fn apply_insert(
        &mut self,
        cleaned: &[char],
        reason: ChangeReason,
        source: ChangeSource,
    ) -> OtpOutcome {
        let mut next: Vec<char> = if cleaned.len() >= self.length {
            // 整码粘贴直接覆盖整个验证码。
            cleaned.iter().copied().take(self.length).collect()
        } else {
            let start = self.selection.start.min(self.chars.len());
            let end = self.selection.end.min(self.chars.len());
            let mut buf = Vec::with_capacity(self.length);
            buf.extend_from_slice(&self.chars[..start]);
            buf.extend_from_slice(cleaned);
            buf.extend_from_slice(&self.chars[end..]);
            buf.truncate(self.length);
            buf
        };
        let caret = if cleaned.len() >= self.length {
            next.len()
        } else {
            (self.selection.start.min(self.chars.len()) + cleaned.len()).min(self.length)
        };
        next.truncate(self.length);
        self.commit_chars(next, caret, reason, source)
    }

    fn commit_chars(
        &mut self,
        next: Vec<char>,
        caret: usize,
        reason: ChangeReason,
        source: ChangeSource,
    ) -> OtpOutcome {
        let was_complete = self.chars.len() == self.length;
        let changed = self.chars != next;
        self.chars = next;
        self.selection = if caret < self.chars.len() {
            OtpSelection {
                start: caret,
                end: caret + 1,
            }
        } else {
            focus_selection(self.chars.len(), self.length)
        };
        if !changed {
            return OtpOutcome {
                value_change: None,
                completed: None,
                selection: self.selection,
            };
        }
        let value = self.value();
        let completed = (!was_complete && self.chars.len() == self.length).then(|| value.clone());
        OtpOutcome {
            value_change: Some(OtpValueChange {
                value,
                details: ChangeDetails::new(reason, source),
            }),
            completed,
            selection: self.selection,
        }
    }
}

const fn focus_selection(len: usize, max_len: usize) -> OtpSelection {
    if len >= max_len {
        OtpSelection {
            start: max_len - 1,
            end: max_len,
        }
    } else {
        OtpSelection {
            start: len,
            end: len,
        }
    }
}

/// 剥离空格与常见连字符、转换全角 ASCII 与跨语种十进制数字后验证是否全部符合模式。
pub fn sanitize_code(text: &str, pattern: OtpPattern) -> Option<Vec<char>> {
    let stripped: Vec<char> = text
        .chars()
        .filter(|&ch| !is_ignorable_separator(ch))
        .map(normalize_fullwidth_ascii)
        .collect();
    if stripped.is_empty() {
        return None;
    }
    if stripped.iter().all(|&ch| pattern.matches_char(ch)) {
        return Some(stripped);
    }
    let plain: Vec<char> = stripped.into_iter().map(normalize_unicode_digit).collect();
    if plain.iter().all(|&ch| pattern.matches_char(ch)) {
        Some(plain)
    } else {
        None
    }
}

const fn is_ignorable_separator(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '-' | '\u{00A0}' | '\u{2010}'..='\u{2015}')
}

const fn normalize_fullwidth_ascii(ch: char) -> char {
    match ch {
        '\u{FF10}'..='\u{FF19}' => char::from_u32(('0' as u32) + (ch as u32 - 0xFF10)).unwrap(),
        '\u{FF21}'..='\u{FF3A}' => char::from_u32(('A' as u32) + (ch as u32 - 0xFF21)).unwrap(),
        '\u{FF41}'..='\u{FF5A}' => char::from_u32(('a' as u32) + (ch as u32 - 0xFF41)).unwrap(),
        _ => ch,
    }
}

/// 将常见非 ASCII 十进制数字（阿拉伯-印地、波斯、天城文、孟加拉文、泰文等）规范化为 `'0'..='9'`。
const fn normalize_unicode_digit(ch: char) -> char {
    let code = ch as u32;
    const ZERO_BASES: [u32; 8] = [
        0x0660, // Arabic-Indic
        0x06F0, // Extended Arabic-Indic (Persian)
        0x0966, // Devanagari
        0x09E6, // Bengali
        0x0E50, // Thai
        0x0ED0, // Lao
        0x1040, // Myanmar
        0xFF10, // Fullwidth
    ];
    let mut i = 0;
    while i < ZERO_BASES.len() {
        let base = ZERO_BASES[i];
        if code >= base && code < base + 10 {
            return char::from_u32(('0' as u32) + (code - base)).unwrap();
        }
        i += 1;
    }
    ch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_normalizes_separators_fullwidth_and_arabic_digits_and_rejects_prose() {
        let mut otp = OtpModel::new(OtpConfig {
            length: 6,
            pattern: OtpPattern::Digits,
            ..Default::default()
        });
        otp.focus();

        // 含非数字散文的文本被完整忽略。
        let rejected = otp.paste("Your code is 123456", ChangeSource::Keyboard);
        assert!(rejected.value_change.is_none());
        assert_eq!(otp.value(), "");

        // 含空格/连字符/全角/阿拉伯数字的整码被规范化并触发 completed。
        let pasted = otp.paste("１２３-٤٥٦", ChangeSource::Keyboard);
        assert_eq!(
            pasted.value_change.as_ref().map(|c| c.value.as_str()),
            Some("123456")
        );
        assert_eq!(
            pasted.value_change.as_ref().map(|c| c.details.reason()),
            Some(ChangeReason::Paste)
        );
        assert_eq!(pasted.completed.as_deref(), Some("123456"));
        assert!(otp.is_complete());
    }

    #[test]
    fn slot_selection_backspace_and_rtl_navigation_work_deterministically() {
        let mut otp = OtpModel::new(OtpConfig {
            length: 4,
            pattern: OtpPattern::Digits,
            ..Default::default()
        });
        otp.focus();
        assert!(otp.slots()[0].has_fake_caret);

        otp.input("1", ChangeSource::Keyboard);
        otp.input("2", ChangeSource::Keyboard);
        assert_eq!(otp.value(), "12");
        assert_eq!(otp.selection(), OtpSelection { start: 2, end: 2 });
        assert!(otp.slots()[2].has_fake_caret);

        // RTL 下 ArrowRight 向后（槽位 1），覆写该槽位。
        let nav = otp.key_navigate(Key::ArrowRight, true);
        assert_eq!(nav, Some(OtpSelection { start: 1, end: 2 }));
        otp.input("9", ChangeSource::Keyboard);
        assert_eq!(otp.value(), "19");

        // Backspace 从末尾空槽位回退删除 '9'。
        let bs = otp.backspace(ChangeSource::Keyboard);
        assert_eq!(
            bs.value_change.as_ref().map(|c| c.value.as_str()),
            Some("1")
        );
        assert_eq!(otp.selection(), OtpSelection { start: 1, end: 1 });
    }

    #[test]
    fn read_only_blocks_user_clear_but_allows_imperative_clear() {
        let mut otp = OtpModel::new(OtpConfig {
            length: 4,
            pattern: OtpPattern::Digits,
            read_only: true,
            ..Default::default()
        });
        assert!(otp.sync_value("1234"));
        let blocked = otp.clear(ChangeReason::ClearPress, ChangeSource::Mouse);
        assert!(blocked.value_change.is_none());
        assert_eq!(otp.value(), "1234");

        let imperative = otp.clear(ChangeReason::Imperative, ChangeSource::Programmatic);
        assert_eq!(
            imperative.value_change.as_ref().map(|c| c.value.as_str()),
            Some("")
        );
        assert_eq!(otp.value(), "");
    }
}
