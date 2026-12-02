//! 日期与时间模式：受支持的字段子集、校验与格式化。
//!
//! 模式语法是 Unicode LDML（TR35）的闭合子集：
//!
//! - `yyyy` 四位年份；`M`/`MM` 月，`d`/`dd` 日；
//! - `H`/`HH` 24 小时制时，`h`/`hh` 12 小时制时，`m`/`mm` 分，`s`/`ss` 秒；
//! - `a` 上午/下午标记（只与 `h` 同用）；
//! - 其余字符是字面量；`'…'` 原样输出其中内容，`''` 表示一个撇号。
//!
//! 单字母数字字段解析 1–2 位数字，双字母字段解析恰好 2 位，`yyyy` 解析恰好
//! 4 位。字段集对日期与时间分别闭合：混用会得到显式的 [`PatternError`]。

use std::fmt;

use super::civil::{CivilDate, TimeOfDay};

/// 模式中的字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PatternField {
    /// 年份（`y`）。
    Year,
    /// 月份（`M`）。
    Month,
    /// 日（`d`）。
    Day,
    /// 24 小时制时（`H`）。
    Hour24,
    /// 12 小时制时（`h`）。
    Hour12,
    /// 分（`m`）。
    Minute,
    /// 秒（`s`）。
    Second,
    /// 上午/下午标记（`a`）。
    DayPeriod,
}

impl PatternField {
    fn name(self) -> &'static str {
        match self {
            Self::Year => "year",
            Self::Month => "month",
            Self::Day => "day",
            Self::Hour24 => "24-hour hour",
            Self::Hour12 => "12-hour hour",
            Self::Minute => "minute",
            Self::Second => "second",
            Self::DayPeriod => "day period",
        }
    }
}

/// 模式编译失败。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    /// 模式为空。
    Empty,
    /// 模式以空白开始或结束；解析会先去掉输入两端的空白，这种模式无法往返。
    EdgeWhitespace,
    /// 出现了不支持或重复次数不对的字段，例如 `yyy`、`EEEE`。
    InvalidField {
        /// 模式中的原文，例如 `yyy`。
        text: String,
    },
    /// 字面量中出现了 ASCII 数字，无法与数字字段区分。
    DigitLiteral,
    /// `'` 没有闭合。
    UnterminatedQuote,
    /// 字段属于另一种模式，例如日期模式里的 `H`。
    FieldNotAllowed {
        /// 不被当前模式接受的字段。
        field: PatternField,
    },
    /// 必需字段缺失。
    MissingField {
        /// 缺失的字段。
        field: PatternField,
    },
    /// 字段重复出现。
    DuplicateField {
        /// 重复的字段。
        field: PatternField,
    },
    /// 同时出现 `H` 与 `h`。
    ConflictingHourFields,
    /// 出现 `a` 但没有 `h`。
    DayPeriodWithoutHour12,
    /// 使用 `h` 但没有 `a`。
    MissingDayPeriod,
}

impl fmt::Display for PatternError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("pattern is empty"),
            Self::EdgeWhitespace => {
                formatter.write_str("pattern must not start or end with whitespace")
            }
            Self::InvalidField { text } => write!(formatter, "unsupported pattern field `{text}`"),
            Self::DigitLiteral => {
                formatter.write_str("pattern literals must not contain ASCII digits")
            }
            Self::UnterminatedQuote => formatter.write_str("pattern quote is not closed"),
            Self::FieldNotAllowed { field } => {
                write!(formatter, "{} is not allowed in this pattern", field.name())
            }
            Self::MissingField { field } => {
                write!(formatter, "pattern is missing the {} field", field.name())
            }
            Self::DuplicateField { field } => {
                write!(formatter, "pattern repeats the {} field", field.name())
            }
            Self::ConflictingHourFields => {
                formatter.write_str("pattern cannot combine 24-hour and 12-hour fields")
            }
            Self::DayPeriodWithoutHour12 => {
                formatter.write_str("day period requires a 12-hour hour field")
            }
            Self::MissingDayPeriod => {
                formatter.write_str("12-hour hour field requires a day period")
            }
        }
    }
}

impl std::error::Error for PatternError {}

/// 日期模式。
///
/// 由 [`DatePattern::parse`] 构造；构造后字段顺序、字面量与字段宽度固定。
/// [`crate::locale::LocaleProvider`] 用它与 locale 表解析和格式化
/// [`CivilDate`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatePattern {
    text: String,
    tokens: Vec<DateToken>,
}

/// 时间模式。
///
/// 与 [`DatePattern`] 同构，只接受时间字段与上午/下午标记。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimePattern {
    text: String,
    tokens: Vec<TimeToken>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RawToken {
    Field(PatternField, u8),
    Literal(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DateToken {
    Year,
    Month(u8),
    Day(u8),
    Literal(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimeToken {
    Hour24(u8),
    Hour12(u8),
    Minute(u8),
    Second(u8),
    DayPeriod,
    Literal(char),
}

impl DatePattern {
    /// 编译日期模式。
    ///
    /// # Errors
    ///
    /// 语法错误与字段集错误见 [`PatternError`]。
    pub fn parse(text: &str) -> Result<Self, PatternError> {
        let raw = tokenize(text)?;
        let mut tokens = Vec::with_capacity(raw.len());
        let mut year = 0u8;
        let mut month = 0u8;
        let mut day = 0u8;
        for token in raw {
            match token {
                RawToken::Literal(character) => tokens.push(DateToken::Literal(character)),
                RawToken::Field(PatternField::Year, _) => {
                    year += 1;
                    tokens.push(DateToken::Year);
                }
                RawToken::Field(PatternField::Month, width) => {
                    month += 1;
                    tokens.push(DateToken::Month(width));
                }
                RawToken::Field(PatternField::Day, width) => {
                    day += 1;
                    tokens.push(DateToken::Day(width));
                }
                RawToken::Field(field, _) => {
                    return Err(PatternError::FieldNotAllowed { field });
                }
            }
        }
        require_once(year, PatternField::Year)?;
        require_once(month, PatternField::Month)?;
        require_once(day, PatternField::Day)?;
        Ok(Self {
            text: text.to_owned(),
            tokens,
        })
    }

    /// 调用方给出的模式原文。
    pub fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn tokens(&self) -> &[DateToken] {
        &self.tokens
    }
}

impl TimePattern {
    /// 编译时间模式。
    ///
    /// # Errors
    ///
    /// 语法错误与字段集错误见 [`PatternError`]。
    pub fn parse(text: &str) -> Result<Self, PatternError> {
        let raw = tokenize(text)?;
        let mut tokens = Vec::with_capacity(raw.len());
        let mut hour24 = 0u8;
        let mut hour12 = 0u8;
        let mut minute = 0u8;
        let mut second = 0u8;
        let mut day_period = 0u8;
        for token in raw {
            match token {
                RawToken::Literal(character) => tokens.push(TimeToken::Literal(character)),
                RawToken::Field(PatternField::Hour24, width) => {
                    hour24 += 1;
                    tokens.push(TimeToken::Hour24(width));
                }
                RawToken::Field(PatternField::Hour12, width) => {
                    hour12 += 1;
                    tokens.push(TimeToken::Hour12(width));
                }
                RawToken::Field(PatternField::Minute, width) => {
                    minute += 1;
                    tokens.push(TimeToken::Minute(width));
                }
                RawToken::Field(PatternField::Second, width) => {
                    second += 1;
                    tokens.push(TimeToken::Second(width));
                }
                RawToken::Field(PatternField::DayPeriod, _) => {
                    day_period += 1;
                    tokens.push(TimeToken::DayPeriod);
                }
                RawToken::Field(field, _) => {
                    return Err(PatternError::FieldNotAllowed { field });
                }
            }
        }
        if hour24 > 0 && hour12 > 0 {
            return Err(PatternError::ConflictingHourFields);
        }
        require_at_most_once(hour24, PatternField::Hour24)?;
        require_at_most_once(hour12, PatternField::Hour12)?;
        require_at_most_once(second, PatternField::Second)?;
        require_at_most_once(day_period, PatternField::DayPeriod)?;
        if hour24 == 0 && hour12 == 0 {
            return Err(PatternError::MissingField {
                field: PatternField::Hour24,
            });
        }
        if hour12 == 1 && day_period == 0 {
            return Err(PatternError::MissingDayPeriod);
        }
        if hour12 == 0 && day_period > 0 {
            return Err(PatternError::DayPeriodWithoutHour12);
        }
        require_once(minute, PatternField::Minute)?;
        Ok(Self {
            text: text.to_owned(),
            tokens,
        })
    }

    /// 调用方给出的模式原文。
    pub fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn tokens(&self) -> &[TimeToken] {
        &self.tokens
    }
}

fn require_once(count: u8, field: PatternField) -> Result<(), PatternError> {
    match count {
        0 => Err(PatternError::MissingField { field }),
        1 => Ok(()),
        _ => Err(PatternError::DuplicateField { field }),
    }
}

fn require_at_most_once(count: u8, field: PatternField) -> Result<(), PatternError> {
    if count > 1 {
        Err(PatternError::DuplicateField { field })
    } else {
        Ok(())
    }
}

fn tokenize(text: &str) -> Result<Vec<RawToken>, PatternError> {
    if text.is_empty() {
        return Err(PatternError::Empty);
    }
    if text.chars().next().is_some_and(char::is_whitespace)
        || text.chars().next_back().is_some_and(char::is_whitespace)
    {
        return Err(PatternError::EdgeWhitespace);
    }
    let characters: Vec<char> = text.chars().collect();
    let mut tokens = Vec::with_capacity(characters.len());
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if character == '\'' {
            index += 1;
            if characters.get(index) == Some(&'\'') {
                tokens.push(RawToken::Literal('\''));
                index += 1;
                continue;
            }
            let mut closed = false;
            while index < characters.len() {
                if characters[index] == '\'' {
                    if characters.get(index + 1) == Some(&'\'') {
                        tokens.push(RawToken::Literal('\''));
                        index += 2;
                    } else {
                        index += 1;
                        closed = true;
                        break;
                    }
                } else {
                    push_literal(&mut tokens, characters[index])?;
                    index += 1;
                }
            }
            if !closed {
                return Err(PatternError::UnterminatedQuote);
            }
        } else if character.is_ascii_alphabetic() {
            let start = index;
            while characters.get(index) == Some(&character) {
                index += 1;
            }
            let width = (index - start) as u8;
            let run: String = characters[start..index].iter().collect();
            let Some(field) = field_of(character) else {
                return Err(PatternError::InvalidField { text: run });
            };
            if !width_allowed(field, width) {
                return Err(PatternError::InvalidField { text: run });
            }
            tokens.push(RawToken::Field(field, width));
        } else if character.is_ascii_digit() {
            return Err(PatternError::DigitLiteral);
        } else {
            tokens.push(RawToken::Literal(character));
            index += 1;
        }
    }
    Ok(tokens)
}

fn push_literal(tokens: &mut Vec<RawToken>, character: char) -> Result<(), PatternError> {
    if character.is_ascii_digit() {
        return Err(PatternError::DigitLiteral);
    }
    tokens.push(RawToken::Literal(character));
    Ok(())
}

fn field_of(character: char) -> Option<PatternField> {
    match character {
        'y' => Some(PatternField::Year),
        'M' => Some(PatternField::Month),
        'd' => Some(PatternField::Day),
        'H' => Some(PatternField::Hour24),
        'h' => Some(PatternField::Hour12),
        'm' => Some(PatternField::Minute),
        's' => Some(PatternField::Second),
        'a' => Some(PatternField::DayPeriod),
        _ => None,
    }
}

fn width_allowed(field: PatternField, width: u8) -> bool {
    match field {
        PatternField::Year => width == 4,
        PatternField::DayPeriod => width == 1,
        PatternField::Month
        | PatternField::Day
        | PatternField::Hour24
        | PatternField::Hour12
        | PatternField::Minute
        | PatternField::Second => width == 1 || width == 2,
    }
}

/// 按模式格式化日期；结果只包含 ASCII 数字，数字本地化由 provider 完成。
pub(super) fn format_date(pattern: &DatePattern, date: CivilDate) -> String {
    let mut out = String::new();
    for token in &pattern.tokens {
        match token {
            DateToken::Year => push_number(&mut out, date.year() as u32, 4),
            DateToken::Month(width) => {
                push_number(&mut out, u32::from(date.month().number()), *width);
            }
            DateToken::Day(width) => push_number(&mut out, u32::from(date.day()), *width),
            DateToken::Literal(character) => out.push(*character),
        }
    }
    out
}

/// 按模式格式化时间；上午/下午标记取 locale 表。
pub(super) fn format_time(pattern: &TimePattern, time: TimeOfDay, am: &str, pm: &str) -> String {
    let mut out = String::new();
    for token in &pattern.tokens {
        match token {
            TimeToken::Hour24(width) => push_number(&mut out, u32::from(time.hour()), *width),
            TimeToken::Hour12(width) => {
                let hour = match time.hour() % 12 {
                    0 => 12,
                    hour => u32::from(hour),
                };
                push_number(&mut out, hour, *width);
            }
            TimeToken::Minute(width) => push_number(&mut out, u32::from(time.minute()), *width),
            TimeToken::Second(width) => push_number(&mut out, u32::from(time.second()), *width),
            TimeToken::DayPeriod => {
                out.push_str(if time.hour() < 12 { am } else { pm });
            }
            TimeToken::Literal(character) => out.push(*character),
        }
    }
    out
}

fn push_number(out: &mut String, value: u32, width: u8) {
    use std::fmt::Write as _;
    write!(out, "{value:0width$}", width = usize::from(width))
        .expect("writing to a String cannot fail");
}
