//! 按模式解析日期与时间。
//!
//! 解析是严格的：输入先去掉两端空白，随后字面量必须逐字符匹配，数字字段
//! 只接受解析 locale 的数字字形，未消费的输入是显式错误。部分日期、越界
//! 日期与非法时段都返回具体错误，不猜测缺失字段。

use std::fmt;

use super::civil::{CivilDate, Month, TimeOfDay};
use super::pattern::{DatePattern, DateToken, PatternField, TimePattern, TimeToken};

/// 日期解析失败。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DateParseError {
    /// 去掉两端空白后输入为空。
    Empty,
    /// 模式还需要字面量或字段，输入已经结束。
    UnexpectedEnd,
    /// 字面量不匹配。
    LiteralMismatch {
        /// 模式期望的字符。
        expected: char,
        /// 输入中的字符；输入已结束时为 `None`。
        found: Option<char>,
    },
    /// 字段位置没有可识别的数字。
    ExpectedDigits {
        /// 正在解析的字段。
        field: PatternField,
        /// 输入中的字符；输入已结束时为 `None`。
        found: Option<char>,
    },
    /// 双字母字段的数字位数不足。
    IncompleteField {
        /// 正在解析的字段。
        field: PatternField,
        /// 模式要求的位数。
        expected: u8,
        /// 实际读到的位数。
        found: u8,
    },
    /// 年份不在 1–9999。
    YearOutOfRange {
        /// 解析出的年份。
        year: u32,
    },
    /// 月份不在 1–12。
    MonthOutOfRange {
        /// 解析出的月份。
        month: u32,
    },
    /// 日不在该月天数范围内。
    DayOutOfRange {
        /// 解析出的年份。
        year: u32,
        /// 解析出的月份。
        month: u32,
        /// 解析出的日。
        day: u32,
    },
    /// 字段之后还有未消费的输入。
    TrailingInput {
        /// 未消费的剩余文本。
        rest: String,
    },
}

impl fmt::Display for DateParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("date input is empty"),
            Self::UnexpectedEnd => {
                formatter.write_str("date input ends before the pattern is complete")
            }
            Self::LiteralMismatch { expected, found } => match found {
                Some(found) => write!(formatter, "expected `{expected}`, found `{found}`"),
                None => write!(formatter, "expected `{expected}`, input ended"),
            },
            Self::ExpectedDigits { field, found } => match found {
                Some(found) => write!(
                    formatter,
                    "expected digits for {}, found `{found}`",
                    field_name(*field)
                ),
                None => write!(
                    formatter,
                    "expected digits for {}, input ended",
                    field_name(*field)
                ),
            },
            Self::IncompleteField {
                field,
                expected,
                found,
            } => write!(
                formatter,
                "expected {expected} digits for {}, found {found}",
                field_name(*field)
            ),
            Self::YearOutOfRange { year } => {
                write!(
                    formatter,
                    "year {year} is outside {}-{}",
                    CivilDate::MIN_YEAR,
                    CivilDate::MAX_YEAR
                )
            }
            Self::MonthOutOfRange { month } => write!(formatter, "month {month} is outside 1-12"),
            Self::DayOutOfRange { year, month, day } => {
                write!(
                    formatter,
                    "day {day} is outside the days of {year}-{month:02}"
                )
            }
            Self::TrailingInput { rest } => write!(formatter, "unconsumed date input `{rest}`"),
        }
    }
}

impl std::error::Error for DateParseError {}

/// 时间解析失败。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimeParseError {
    /// 去掉两端空白后输入为空。
    Empty,
    /// 模式还需要字面量或字段，输入已经结束。
    UnexpectedEnd,
    /// 字面量不匹配。
    LiteralMismatch {
        /// 模式期望的字符。
        expected: char,
        /// 输入中的字符；输入已结束时为 `None`。
        found: Option<char>,
    },
    /// 字段位置没有可识别的数字。
    ExpectedDigits {
        /// 正在解析的字段。
        field: PatternField,
        /// 输入中的字符；输入已结束时为 `None`。
        found: Option<char>,
    },
    /// 双字母字段的数字位数不足。
    IncompleteField {
        /// 正在解析的字段。
        field: PatternField,
        /// 模式要求的位数。
        expected: u8,
        /// 实际读到的位数。
        found: u8,
    },
    /// 时不在模式允许的范围内。
    HourOutOfRange {
        /// 解析出的时。
        hour: u32,
    },
    /// 分不在 0–59。
    MinuteOutOfRange {
        /// 解析出的分。
        minute: u32,
    },
    /// 秒不在 0–59。
    SecondOutOfRange {
        /// 解析出的秒。
        second: u32,
    },
    /// 输入与 locale 的上午/下午标记都不匹配。
    DayPeriodMismatch {
        /// 字符位置。
        position: usize,
    },
    /// 字段之后还有未消费的输入。
    TrailingInput {
        /// 未消费的剩余文本。
        rest: String,
    },
}

impl fmt::Display for TimeParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("time input is empty"),
            Self::UnexpectedEnd => {
                formatter.write_str("time input ends before the pattern is complete")
            }
            Self::LiteralMismatch { expected, found } => match found {
                Some(found) => write!(formatter, "expected `{expected}`, found `{found}`"),
                None => write!(formatter, "expected `{expected}`, input ended"),
            },
            Self::ExpectedDigits { field, found } => match found {
                Some(found) => write!(
                    formatter,
                    "expected digits for {}, found `{found}`",
                    field_name(*field)
                ),
                None => write!(
                    formatter,
                    "expected digits for {}, input ended",
                    field_name(*field)
                ),
            },
            Self::IncompleteField {
                field,
                expected,
                found,
            } => write!(
                formatter,
                "expected {expected} digits for {}, found {found}",
                field_name(*field)
            ),
            Self::HourOutOfRange { hour } => {
                write!(formatter, "hour {hour} is outside the pattern range")
            }
            Self::MinuteOutOfRange { minute } => {
                write!(formatter, "minute {minute} is outside 0-59")
            }
            Self::SecondOutOfRange { second } => {
                write!(formatter, "second {second} is outside 0-59")
            }
            Self::DayPeriodMismatch { position } => {
                write!(
                    formatter,
                    "day period at position {position} does not match the locale"
                )
            }
            Self::TrailingInput { rest } => write!(formatter, "unconsumed time input `{rest}`"),
        }
    }
}

impl std::error::Error for TimeParseError {}

fn field_name(field: PatternField) -> &'static str {
    match field {
        PatternField::Year => "year",
        PatternField::Month => "month",
        PatternField::Day => "day",
        PatternField::Hour24 | PatternField::Hour12 => "hour",
        PatternField::Minute => "minute",
        PatternField::Second => "second",
        PatternField::DayPeriod => "day period",
    }
}

enum FieldError {
    ExpectedDigits { found: Option<char> },
    Incomplete { expected: u8, found: u8 },
}

/// 借用调用方字符缓冲的游标；索引按字符计数，错误位置直接可用。
struct Scanner<'a> {
    characters: &'a [char],
    index: usize,
}

impl<'a> Scanner<'a> {
    fn new(characters: &'a [char]) -> Self {
        Self {
            characters,
            index: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.characters.get(self.index).copied()
    }

    fn advance(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.index += 1;
        Some(character)
    }

    fn position(&self) -> usize {
        self.index
    }

    fn consume(&mut self, text: &str) -> bool {
        let mut probe = self.index;
        for expected in text.chars() {
            if self.characters.get(probe) != Some(&expected) {
                return false;
            }
            probe += 1;
        }
        self.index = probe;
        true
    }

    fn rest(&self) -> String {
        self.characters[self.index..].iter().collect()
    }
}

fn digit_value(character: char, digits: &[char; 10]) -> Option<u8> {
    digits
        .iter()
        .position(|digit| *digit == character)
        .map(|index| index as u8)
}

fn read_number(
    scanner: &mut Scanner<'_>,
    digits: &[char; 10],
    width: u8,
) -> Result<u32, FieldError> {
    let exact = width > 1;
    let maximum = if exact { width } else { 2 };
    let mut value = 0u32;
    let mut count = 0u8;
    while count < maximum {
        let Some(digit) = scanner
            .peek()
            .and_then(|character| digit_value(character, digits))
        else {
            break;
        };
        scanner.advance();
        value = value * 10 + u32::from(digit);
        count += 1;
    }
    if count == 0 {
        return Err(FieldError::ExpectedDigits {
            found: scanner.peek(),
        });
    }
    if exact && count < width {
        return Err(FieldError::Incomplete {
            expected: width,
            found: count,
        });
    }
    Ok(value)
}

fn read_literal(scanner: &mut Scanner<'_>, expected: char) -> Result<(), (char, Option<char>)> {
    match scanner.advance() {
        Some(found) if found == expected => Ok(()),
        Some(found) => Err((expected, Some(found))),
        None => Err((expected, None)),
    }
}

/// 按模式解析日期。
pub(super) fn parse_date(
    pattern: &DatePattern,
    input: &str,
    digits: &[char; 10],
) -> Result<CivilDate, DateParseError> {
    let text = input.trim();
    if text.is_empty() {
        return Err(DateParseError::Empty);
    }
    let characters: Vec<char> = text.chars().collect();
    let mut scanner = Scanner::new(&characters);
    let mut year = 0u32;
    let mut month = 0u32;
    let mut day = 0u32;
    for token in pattern.tokens() {
        match token {
            DateToken::Literal(expected) => {
                read_literal(&mut scanner, *expected).map_err(|(expected, found)| {
                    if found.is_none() {
                        DateParseError::UnexpectedEnd
                    } else {
                        DateParseError::LiteralMismatch { expected, found }
                    }
                })?
            }
            DateToken::Year => {
                year = read_field(&mut scanner, digits, PatternField::Year, 4)?;
            }
            DateToken::Month(width) => {
                month = read_field(&mut scanner, digits, PatternField::Month, *width)?;
            }
            DateToken::Day(width) => {
                day = read_field(&mut scanner, digits, PatternField::Day, *width)?;
            }
        }
    }
    if scanner.peek().is_some() {
        return Err(DateParseError::TrailingInput {
            rest: scanner.rest(),
        });
    }
    if !(1..=9999).contains(&year) {
        return Err(DateParseError::YearOutOfRange { year });
    }
    let month_value = if (1..=12).contains(&month) {
        Month::from_number(month as u8).expect("month is in range")
    } else {
        return Err(DateParseError::MonthOutOfRange { month });
    };
    if day == 0 || day > u32::from(month_value.days_in(year as i32)) {
        return Err(DateParseError::DayOutOfRange { year, month, day });
    }
    CivilDate::new(year as i32, month_value, day as u8).map_err(|_| DateParseError::DayOutOfRange {
        year,
        month,
        day,
    })
}

fn read_field(
    scanner: &mut Scanner<'_>,
    digits: &[char; 10],
    field: PatternField,
    width: u8,
) -> Result<u32, DateParseError> {
    read_number(scanner, digits, width).map_err(|error| match error {
        FieldError::ExpectedDigits { found } => DateParseError::ExpectedDigits { field, found },
        FieldError::Incomplete { expected, found } => DateParseError::IncompleteField {
            field,
            expected,
            found,
        },
    })
}

fn read_time_field(
    scanner: &mut Scanner<'_>,
    digits: &[char; 10],
    field: PatternField,
    width: u8,
) -> Result<u32, TimeParseError> {
    read_number(scanner, digits, width).map_err(|error| match error {
        FieldError::ExpectedDigits { found } => TimeParseError::ExpectedDigits { field, found },
        FieldError::Incomplete { expected, found } => TimeParseError::IncompleteField {
            field,
            expected,
            found,
        },
    })
}

/// 按模式解析时间。
pub(super) fn parse_time(
    pattern: &TimePattern,
    input: &str,
    digits: &[char; 10],
    am: &str,
    pm: &str,
) -> Result<TimeOfDay, TimeParseError> {
    let text = input.trim();
    if text.is_empty() {
        return Err(TimeParseError::Empty);
    }
    let characters: Vec<char> = text.chars().collect();
    let mut scanner = Scanner::new(&characters);
    let mut hour24 = None;
    let mut hour12 = None;
    let mut minute = 0u32;
    let mut second = 0u32;
    let mut afternoon = None;
    for token in pattern.tokens() {
        match token {
            TimeToken::Literal(expected) => {
                read_literal(&mut scanner, *expected).map_err(|(expected, found)| {
                    if found.is_none() {
                        TimeParseError::UnexpectedEnd
                    } else {
                        TimeParseError::LiteralMismatch { expected, found }
                    }
                })?
            }
            TimeToken::Hour24(width) => {
                hour24 = Some(read_time_field(
                    &mut scanner,
                    digits,
                    PatternField::Hour24,
                    *width,
                )?);
            }
            TimeToken::Hour12(width) => {
                hour12 = Some(read_time_field(
                    &mut scanner,
                    digits,
                    PatternField::Hour12,
                    *width,
                )?);
            }
            TimeToken::Minute(width) => {
                minute = read_time_field(&mut scanner, digits, PatternField::Minute, *width)?;
            }
            TimeToken::Second(width) => {
                second = read_time_field(&mut scanner, digits, PatternField::Second, *width)?;
            }
            TimeToken::DayPeriod => {
                let position = scanner.position();
                if scanner.consume(am) {
                    afternoon = Some(false);
                } else if scanner.consume(pm) {
                    afternoon = Some(true);
                } else if scanner.peek().is_none() {
                    return Err(TimeParseError::UnexpectedEnd);
                } else {
                    return Err(TimeParseError::DayPeriodMismatch { position });
                }
            }
        }
    }
    if scanner.peek().is_some() {
        return Err(TimeParseError::TrailingInput {
            rest: scanner.rest(),
        });
    }
    let hour = match (hour24, hour12) {
        (Some(hour), None) => {
            if hour > 23 {
                return Err(TimeParseError::HourOutOfRange { hour });
            }
            hour
        }
        (None, Some(hour)) => {
            if !(1..=12).contains(&hour) {
                return Err(TimeParseError::HourOutOfRange { hour });
            }
            match (afternoon, hour) {
                (Some(false), 12) => 0,
                (Some(true), 12) => 12,
                (Some(true), hour) => hour + 12,
                (Some(false) | None, hour) => hour,
            }
        }
        _ => {
            // 模式编译保证恰好一种小时字段；分支只为保持 match 完备。
            return Err(TimeParseError::UnexpectedEnd);
        }
    };
    if minute > 59 {
        return Err(TimeParseError::MinuteOutOfRange { minute });
    }
    if second > 59 {
        return Err(TimeParseError::SecondOutOfRange { second });
    }
    TimeOfDay::new(hour as u8, minute as u8, second as u8)
        .map_err(|_| TimeParseError::HourOutOfRange { hour })
}
