//! 快捷键按键与修饰键解析、匹配与平台格式化。

use std::fmt;

use zenui_view::{Code, Key, Modifiers};

/// 解析 `mod`（与 `$mod`）以及格式化提示所依据的平台约定。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShortcutPlatform {
    /// Windows / Linux：`mod` 映射为 `Control`。
    #[default]
    Standard,
    /// Apple 平台：`mod` 映射为 `Meta`（Command）。
    Apple,
}

/// 快捷键字符串解析错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutParseError {
    /// 原始声明串。
    pub input: String,
    /// 失败原因。
    pub reason: &'static str,
}

impl ShortcutParseError {
    fn new(input: &str, reason: &'static str) -> Self {
        Self {
            input: input.to_owned(),
            reason,
        }
    }
}

impl fmt::Display for ShortcutParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid shortcut {:?}: {}", self.input, self.reason)
    }
}

impl std::error::Error for ShortcutParseError {}

/// 单条按键组合（如 `mod+k`、`ctrl+shift+z`、`escape`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutChord {
    key: Key,
    /// 平台无关的主命令修饰键（`mod` / `$mod`）。
    primary_mod: bool,
    control: bool,
    alt: bool,
    shift: bool,
    meta: bool,
}

impl ShortcutChord {
    /// 解析单条 `+` 分隔的按键组合（大小写不敏感）。
    ///
    /// # Errors
    ///
    /// 文本为空、修饰键未知或重复、缺少主键或主键无法识别时返回
    /// [`ShortcutParseError`]。
    pub fn parse(text: &str) -> Result<Self, ShortcutParseError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(ShortcutParseError::new(text, "the shortcut is empty"));
        }
        // 支持把 `+` 本身作为主键，例如 `mod++` 或 `+`；拒绝前导 `+`（如 `+k`、`++`）。
        let (mods_str, key_str) = if trimmed == "+" {
            ("", "+")
        } else if let Some(prefix) = trimmed.strip_suffix("++") {
            if prefix.trim().is_empty() {
                return Err(ShortcutParseError::new(text, "empty modifier token"));
            }
            (prefix, "+")
        } else if let Some((mods, key)) = trimmed.rsplit_once('+') {
            if mods.trim().is_empty() {
                return Err(ShortcutParseError::new(text, "empty modifier token"));
            }
            (mods, key)
        } else {
            ("", trimmed)
        };
        let mut primary_mod = false;
        let mut control = false;
        let mut alt = false;
        let mut shift = false;
        let mut meta = false;

        if !mods_str.is_empty() {
            for token in mods_str.split('+') {
                let token = token.trim();
                if token.is_empty() {
                    return Err(ShortcutParseError::new(text, "empty modifier token"));
                }
                if token.eq_ignore_ascii_case("mod") || token.eq_ignore_ascii_case("$mod") {
                    if primary_mod {
                        return Err(ShortcutParseError::new(text, "mod is repeated"));
                    }
                    primary_mod = true;
                } else if token.eq_ignore_ascii_case("ctrl")
                    || token.eq_ignore_ascii_case("control")
                {
                    if control {
                        return Err(ShortcutParseError::new(text, "control is repeated"));
                    }
                    control = true;
                } else if token.eq_ignore_ascii_case("alt")
                    || token.eq_ignore_ascii_case("option")
                    || token.eq_ignore_ascii_case("opt")
                {
                    if alt {
                        return Err(ShortcutParseError::new(text, "alt is repeated"));
                    }
                    alt = true;
                } else if token.eq_ignore_ascii_case("shift") {
                    if shift {
                        return Err(ShortcutParseError::new(text, "shift is repeated"));
                    }
                    shift = true;
                } else if token.eq_ignore_ascii_case("meta")
                    || token.eq_ignore_ascii_case("cmd")
                    || token.eq_ignore_ascii_case("command")
                    || token.eq_ignore_ascii_case("super")
                {
                    if meta {
                        return Err(ShortcutParseError::new(text, "meta is repeated"));
                    }
                    meta = true;
                } else {
                    return Err(ShortcutParseError::new(text, "unknown modifier"));
                }
            }
        }

        let key = parse_key(key_str.trim())
            .ok_or_else(|| ShortcutParseError::new(text, "unknown or unsupported key"))?;
        Ok(Self {
            key,
            primary_mod,
            control,
            alt,
            shift,
            meta,
        })
    }

    /// 主键（字符键已归一化为小写）。
    pub const fn key(self) -> Key {
        self.key
    }

    /// 在给定平台上解析后的精确修饰键要求。
    pub const fn resolved_modifiers(self, platform: ShortcutPlatform) -> Modifiers {
        let control =
            self.control || (self.primary_mod && matches!(platform, ShortcutPlatform::Standard));
        let meta = self.meta || (self.primary_mod && matches!(platform, ShortcutPlatform::Apple));
        Modifiers::new(self.shift, control, self.alt, meta)
    }

    /// 是否带有命令修饰键（Control、Alt 或 Meta，含 `mod`）。
    ///
    /// 输入焦点默认门（`AllowInInput::Modifier`）只放行带命令修饰键的组合；
    /// 单独的字符键或只带 Shift 的键仍属于文本输入。
    pub const fn has_command_modifier(self, platform: ShortcutPlatform) -> bool {
        let m = self.resolved_modifiers(platform);
        m.control() || m.alt() || m.meta()
    }

    /// 这次按键与修饰键是否匹配本组合（不含物理键回落；非字母数字且未声明
    /// `shift` 的符号组合允许宿主按布局附带 `Shift`，例如美式键盘上的 `?`）。
    pub fn matches(self, key: Key, modifiers: Modifiers, platform: ShortcutPlatform) -> bool {
        self.matches_with_code(key, None, modifiers, platform)
    }

    /// 按逻辑键、可选物理键与修饰键匹配本组合。
    ///
    /// - 对 `a..=z` / `0..=9`：逻辑键直接命中即匹配；若逻辑键是另一个拉丁字母或数字
    ///   （表示不同键盘布局的另一个键位），则拒绝；否则（如 Apple `Option+N` 产生死键
    ///   字符或非拉丁布局）回落到物理键 [`Code`] 匹配。
    /// - 对未显式要求 `Shift` 的单字符符号组合（如 `?`、`+`）：允许布局输入该符号时
    ///   附带的 `Shift`，同时仍严格匹配 Control/Alt/Meta。
    pub fn matches_with_code(
        self,
        key: Key,
        code: Option<Code>,
        modifiers: Modifiers,
        platform: ShortcutPlatform,
    ) -> bool {
        let expected_mods = self.resolved_modifiers(platform);
        if modifiers.meta() != expected_mods.meta()
            || modifiers.control() != expected_mods.control()
            || modifiers.alt() != expected_mods.alt()
        {
            return false;
        }
        let is_unshifted_symbol = !self.shift
            && matches!(
                self.key,
                Key::Character(ch)
                    if !ch.is_ascii_digit()
                        && ch.to_lowercase().eq(ch.to_uppercase())
            );
        if !is_unshifted_symbol && modifiers.shift() != expected_mods.shift() {
            return false;
        }
        matches_key(key, code, self.key)
    }

    /// 面向帮助面板的平台提示文本（如 `Ctrl+K`、`⌘K`）。
    pub fn hint(self, platform: ShortcutPlatform) -> String {
        let mods = self.resolved_modifiers(platform);
        let key_label = format_key_hint(self.key);
        match platform {
            ShortcutPlatform::Apple => {
                let mut out = String::new();
                if mods.control() {
                    out.push('⌃');
                }
                if mods.alt() {
                    out.push('⌥');
                }
                if mods.shift() {
                    out.push('⇧');
                }
                if mods.meta() {
                    out.push('⌘');
                }
                out.push_str(&key_label);
                out
            }
            ShortcutPlatform::Standard => {
                let mut parts = Vec::with_capacity(5);
                if mods.control() {
                    parts.push("Ctrl");
                }
                if mods.alt() {
                    parts.push("Alt");
                }
                if mods.shift() {
                    parts.push("Shift");
                }
                if mods.meta() {
                    parts.push("Meta");
                }
                parts.push(&key_label);
                parts.join("+")
            }
        }
    }

    /// 面向辅助技术的 `aria-keyshortcuts` 规范串（如 `Control+K`、`Meta+K`）。
    pub fn aria_keyshortcuts(self, platform: ShortcutPlatform) -> String {
        let mods = self.resolved_modifiers(platform);
        let key_label = format_key_aria(self.key);
        let mut parts = Vec::with_capacity(5);
        if mods.control() {
            parts.push("Control");
        }
        if mods.alt() {
            parts.push("Alt");
        }
        if mods.shift() {
            parts.push("Shift");
        }
        if mods.meta() {
            parts.push("Meta");
        }
        parts.push(&key_label);
        parts.join("+")
    }

    /// 按指定平台解析后的规范键（用于同平台重复绑定诊断）。
    pub(crate) fn canonical_for(self, platform: ShortcutPlatform) -> String {
        self.aria_keyshortcuts(platform)
    }
}

/// 一组由空格分隔的候选按键组合（如 `"mod+shift+z mod+y"`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutSpec {
    raw: String,
    chords: Vec<ShortcutChord>,
}

impl ShortcutSpec {
    /// 解析空格分隔的一条或多条按键组合。
    ///
    /// # Errors
    ///
    /// 声明为空或任一组合解析失败时返回 [`ShortcutParseError`]。
    pub fn parse(text: &str) -> Result<Self, ShortcutParseError> {
        let tokens: Vec<&str> = text.split_whitespace().collect();
        if tokens.is_empty() {
            return Err(ShortcutParseError::new(text, "the shortcut is empty"));
        }
        let mut chords = Vec::with_capacity(tokens.len());
        for token in tokens {
            chords.push(ShortcutChord::parse(token)?);
        }
        Ok(Self {
            raw: text.trim().to_owned(),
            chords,
        })
    }

    /// 原始声明文本。
    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// 解析得到的全部候选组合。
    pub fn chords(&self) -> &[ShortcutChord] {
        &self.chords
    }

    /// 返回第一条匹配给定按键与修饰键的组合。
    pub fn matched(
        &self,
        key: Key,
        modifiers: Modifiers,
        platform: ShortcutPlatform,
    ) -> Option<ShortcutChord> {
        self.matched_with_code(key, None, modifiers, platform)
    }

    /// 返回第一条匹配给定逻辑键、可选物理键与修饰键的组合。
    pub fn matched_with_code(
        &self,
        key: Key,
        code: Option<Code>,
        modifiers: Modifiers,
        platform: ShortcutPlatform,
    ) -> Option<ShortcutChord> {
        self.chords
            .iter()
            .copied()
            .find(|chord| chord.matches_with_code(key, code, modifiers, platform))
    }

    /// 面向帮助面板的提示文本（按首条组合展示，与 UI SDK 一致）。
    pub fn hint(&self, platform: ShortcutPlatform) -> String {
        self.chords
            .first()
            .map(|chord| chord.hint(platform))
            .unwrap_or_default()
    }

    /// 全部候选组合以空格连接的 `aria-keyshortcuts` 规范串。
    pub fn aria_keyshortcuts(&self, platform: ShortcutPlatform) -> String {
        self.chords
            .iter()
            .map(|chord| chord.aria_keyshortcuts(platform))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn lowercase_char(ch: char) -> char {
    let mut lower = ch.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(single), None) => single,
        _ => ch.to_ascii_lowercase(),
    }
}

fn normalize_key(key: Key) -> Key {
    match key {
        Key::Character(ch) => Key::Character(lowercase_char(ch)),
        other => other,
    }
}

fn matches_key(key: Key, code: Option<Code>, target: Key) -> bool {
    let typed = normalize_key(key);
    if let Key::Character(ch) = target
        && (ch.is_ascii_lowercase() || ch.is_ascii_digit())
    {
        if typed == target {
            return true;
        }
        if matches!(
            typed,
            Key::Character(typed_ch) if typed_ch.is_ascii_lowercase() || typed_ch.is_ascii_digit()
        ) {
            return false;
        }
        return match code {
            Some(Code::Key(physical)) if ch.is_ascii_lowercase() => {
                physical.to_ascii_lowercase() == ch
            }
            Some(Code::Digit(digit)) if ch.is_ascii_digit() => digit == (ch as u8 - b'0'),
            _ => false,
        };
    }
    typed == target
}

fn parse_key(text: &str) -> Option<Key> {
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    match lower.as_str() {
        "escape" | "esc" => return Some(Key::Escape),
        "enter" | "return" => return Some(Key::Enter),
        "tab" => return Some(Key::Tab),
        "space" | "spacebar" => return Some(Key::Space),
        "backspace" => return Some(Key::Backspace),
        "delete" | "del" => return Some(Key::Delete),
        "insert" | "ins" => return Some(Key::Insert),
        "arrowleft" | "left" => return Some(Key::ArrowLeft),
        "arrowright" | "right" => return Some(Key::ArrowRight),
        "arrowup" | "up" => return Some(Key::ArrowUp),
        "arrowdown" | "down" => return Some(Key::ArrowDown),
        "home" => return Some(Key::Home),
        "end" => return Some(Key::End),
        "pageup" | "pgup" => return Some(Key::PageUp),
        "pagedown" | "pgdn" => return Some(Key::PageDown),
        _ => {}
    }
    if let Some(rest) = lower.strip_prefix('f')
        && !rest.is_empty()
        && let Ok(num) = rest.parse::<u8>()
        && (1..=24).contains(&num)
    {
        return Some(Key::Function(num));
    }
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_none() && !ch.is_control() {
        return Some(Key::Character(lowercase_char(ch)));
    }
    None
}

fn format_key_hint(key: Key) -> String {
    match key {
        Key::Escape => String::from("Esc"),
        Key::Enter => String::from("Enter"),
        Key::Tab => String::from("Tab"),
        Key::Space => String::from("Space"),
        Key::Backspace => String::from("Backspace"),
        Key::Delete => String::from("Delete"),
        Key::Insert => String::from("Insert"),
        Key::ArrowLeft => String::from("←"),
        Key::ArrowRight => String::from("→"),
        Key::ArrowUp => String::from("↑"),
        Key::ArrowDown => String::from("↓"),
        Key::Home => String::from("Home"),
        Key::End => String::from("End"),
        Key::PageUp => String::from("PageUp"),
        Key::PageDown => String::from("PageDown"),
        Key::Character(ch) => ch.to_uppercase().collect(),
        Key::Function(n) => format!("F{n}"),
        Key::Other => String::from("Unknown"),
    }
}

fn format_key_aria(key: Key) -> String {
    match key {
        Key::Escape => String::from("Escape"),
        Key::Enter => String::from("Enter"),
        Key::Tab => String::from("Tab"),
        Key::Space => String::from("Space"),
        Key::Backspace => String::from("Backspace"),
        Key::Delete => String::from("Delete"),
        Key::Insert => String::from("Insert"),
        Key::ArrowLeft => String::from("ArrowLeft"),
        Key::ArrowRight => String::from("ArrowRight"),
        Key::ArrowUp => String::from("ArrowUp"),
        Key::ArrowDown => String::from("ArrowDown"),
        Key::Home => String::from("Home"),
        Key::End => String::from("End"),
        Key::PageUp => String::from("PageUp"),
        Key::PageDown => String::from("PageDown"),
        Key::Character('+') => String::from("plus"),
        Key::Character(ch) => ch.to_ascii_uppercase().to_string(),
        Key::Function(n) => format!("F{n}"),
        Key::Other => String::from("Unidentified"),
    }
}
