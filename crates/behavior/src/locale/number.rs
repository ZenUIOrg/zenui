//! 数字的 locale 化格式化与解析。
//!
//! [`NumberFormat`] 描述十进制分隔符、可选的千位分隔符、分组大小与小数位
//! 上下限；数字字形来自 locale 表，由 provider 在边界传入。格式化拒绝
//! 非有限值；解析只接受该 locale 的数字字形与分隔符，分组位置错误、多个
//! 小数点、缺失整数或小数部分都是显式错误。

use std::fmt;

/// 十进制数字的格式化参数。
///
/// locale 表提供默认值；应用可以构造自定义值再交给 provider 覆盖小数位
/// 或分组。分隔符在构造时校验，格式化与解析只接受这里登记的形状。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberFormat {
    decimal_separator: char,
    group_separator: Option<char>,
    grouping_size: u8,
    minimum_fraction_digits: u8,
    maximum_fraction_digits: u8,
}

impl NumberFormat {
    /// 允许的最大小数位数。
    pub const MAX_FRACTION_DIGITS: u8 = 15;

    /// 构造数字格式。
    ///
    /// `grouping_size` 只在提供千位分隔符时生效，取值 1–4；没有分隔符时被
    /// 规范化为 0。小数位上限最多 [`Self::MAX_FRACTION_DIGITS`]。
    ///
    /// # Errors
    ///
    /// 分隔符是数字、正负号或空白，两个分隔符相同，分组大小越界，或小数位
    /// 下限大于上限/上限过大时返回 [`NumberFormatError`]。
    pub fn new(
        decimal_separator: char,
        group_separator: Option<char>,
        grouping_size: u8,
        minimum_fraction_digits: u8,
        maximum_fraction_digits: u8,
    ) -> Result<Self, NumberFormatError> {
        if !separator_allowed(decimal_separator) {
            return Err(NumberFormatError::InvalidSeparator {
                separator: decimal_separator,
            });
        }
        if let Some(separator) = group_separator {
            if !separator_allowed(separator) {
                return Err(NumberFormatError::InvalidSeparator { separator });
            }
            if separator == decimal_separator {
                return Err(NumberFormatError::DuplicateSeparator);
            }
        }
        if group_separator.is_some() && !(1..=4).contains(&grouping_size) {
            return Err(NumberFormatError::GroupingSizeOutOfRange {
                size: grouping_size,
            });
        }
        if maximum_fraction_digits > Self::MAX_FRACTION_DIGITS
            || minimum_fraction_digits > maximum_fraction_digits
        {
            return Err(NumberFormatError::FractionDigitsOutOfRange {
                minimum: minimum_fraction_digits,
                maximum: maximum_fraction_digits,
            });
        }
        Ok(Self {
            decimal_separator,
            group_separator,
            grouping_size: if group_separator.is_some() {
                grouping_size
            } else {
                0
            },
            minimum_fraction_digits,
            maximum_fraction_digits,
        })
    }

    /// 十进制分隔符。
    pub const fn decimal_separator(self) -> char {
        self.decimal_separator
    }

    /// 千位分隔符；不分组时为 `None`。
    pub const fn group_separator(self) -> Option<char> {
        self.group_separator
    }

    /// 分组大小；不分组时为 0。
    pub const fn grouping_size(self) -> u8 {
        self.grouping_size
    }

    /// 最少小数位数。
    pub const fn minimum_fraction_digits(self) -> u8 {
        self.minimum_fraction_digits
    }

    /// 最多小数位数。
    pub const fn maximum_fraction_digits(self) -> u8 {
        self.maximum_fraction_digits
    }
}

fn separator_allowed(separator: char) -> bool {
    !separator.is_ascii_digit()
        && separator != '-'
        && separator != '+'
        && !separator.is_whitespace()
}

/// 数字格式构造或格式化失败。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberFormatError {
    /// 格式化值是 NaN 或无穷大。
    NotFinite,
    /// 分隔符是数字、正负号或空白。
    InvalidSeparator {
        /// 被拒绝的分隔符。
        separator: char,
    },
    /// 十进制与千位分隔符相同。
    DuplicateSeparator,
    /// 分组大小越界（只允许 1–4）。
    GroupingSizeOutOfRange {
        /// 调用方给出的大小。
        size: u8,
    },
    /// 小数位下限大于上限，或上限超过允许值。
    FractionDigitsOutOfRange {
        /// 最少小数位数。
        minimum: u8,
        /// 最多小数位数。
        maximum: u8,
    },
}

impl fmt::Display for NumberFormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite => formatter.write_str("cannot format a non-finite number"),
            Self::InvalidSeparator { separator } => {
                write!(formatter, "`{separator}` cannot be a number separator")
            }
            Self::DuplicateSeparator => {
                formatter.write_str("decimal and grouping separators must differ")
            }
            Self::GroupingSizeOutOfRange { size } => {
                write!(formatter, "grouping size {size} is outside 1-4")
            }
            Self::FractionDigitsOutOfRange { minimum, maximum } => write!(
                formatter,
                "fraction digits {minimum}..={maximum} are invalid (maximum is {})",
                NumberFormat::MAX_FRACTION_DIGITS
            ),
        }
    }
}

impl std::error::Error for NumberFormatError {}

/// 数字解析失败。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NumberParseError {
    /// 去掉两端空白后输入为空。
    Empty,
    /// 出现不属于该 locale 的数字或分隔符。
    InvalidDigit {
        /// 被拒绝的字符。
        character: char,
        /// 字符位置（从 0 开始，含正负号）。
        position: usize,
    },
    /// 千位分隔符位置不符合分组大小，或在整数部分之后出现。
    MisplacedGrouping,
    /// 输入中出现第二个小数分隔符。
    MultipleDecimalSeparators {
        /// 第二个分隔符的字符位置。
        position: usize,
    },
    /// 小数分隔符之前没有整数位。
    MissingIntegerDigits,
    /// 小数分隔符之后没有小数位。
    MissingFractionDigits,
    /// 数值超出 `f64` 的有限范围。
    OutOfRange,
}

impl fmt::Display for NumberParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("number input is empty"),
            Self::InvalidDigit {
                character,
                position,
            } => {
                write!(
                    formatter,
                    "`{character}` at position {position} is not a locale digit"
                )
            }
            Self::MisplacedGrouping => formatter.write_str("grouping separator is misplaced"),
            Self::MultipleDecimalSeparators { position } => {
                write!(formatter, "second decimal separator at position {position}")
            }
            Self::MissingIntegerDigits => formatter.write_str("number input has no integer digits"),
            Self::MissingFractionDigits => formatter
                .write_str("number input has no fraction digits after the decimal separator"),
            Self::OutOfRange => formatter.write_str("number is outside the finite f64 range"),
        }
    }
}

impl std::error::Error for NumberParseError {}

/// 按格式与 locale 数字字形格式化数字。
pub(super) fn format(
    format: &NumberFormat,
    value: f64,
    digits: &[char; 10],
) -> Result<String, NumberFormatError> {
    if !value.is_finite() {
        return Err(NumberFormatError::NotFinite);
    }
    let negative = value.is_sign_negative() && value != 0.0;
    let magnitude = value.abs();
    let rendered = format!(
        "{:.*}",
        usize::from(format.maximum_fraction_digits),
        magnitude
    );
    let (integer, rendered_fraction) = match rendered.split_once('.') {
        Some((integer, fraction)) => (integer, fraction),
        None => (rendered.as_str(), ""),
    };
    let mut fraction = String::from(rendered_fraction);
    while fraction.len() > usize::from(format.minimum_fraction_digits) && fraction.ends_with('0') {
        fraction.pop();
    }
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    push_grouped(&mut out, integer, format, digits);
    if !fraction.is_empty() {
        out.push(format.decimal_separator);
        for character in fraction.chars() {
            out.push(localize(character, digits));
        }
    }
    Ok(out)
}

fn push_grouped(out: &mut String, integer: &str, format: &NumberFormat, digits: &[char; 10]) {
    let size = usize::from(format.grouping_size());
    let Some(group_separator) = format.group_separator().filter(|_| size > 0) else {
        for character in integer.chars() {
            out.push(localize(character, digits));
        }
        return;
    };
    let length = integer.len();
    for (index, character) in integer.chars().enumerate() {
        // 从右往左每 size 位一组；`length - index` 是当前字符右侧的位数。
        if index > 0 && (length - index).is_multiple_of(size) {
            out.push(group_separator);
        }
        out.push(localize(character, digits));
    }
}

fn localize(character: char, digits: &[char; 10]) -> char {
    match character.to_digit(10) {
        Some(digit) => digits[digit as usize],
        None => character,
    }
}

/// 按格式与 locale 数字字形解析数字。
pub(super) fn parse(
    format: &NumberFormat,
    input: &str,
    digits: &[char; 10],
) -> Result<f64, NumberParseError> {
    let text = input.trim();
    if text.is_empty() {
        return Err(NumberParseError::Empty);
    }
    let characters: Vec<char> = text.chars().collect();
    let mut index = 0;
    let mut negative = false;
    match characters.first() {
        Some('-') => {
            negative = true;
            index = 1;
        }
        Some('+') => index = 1,
        _ => {}
    }
    let mut integer = String::new();
    let mut fraction = String::new();
    let mut group_segments = Vec::new();
    let mut segment_length = 0usize;
    let mut seen_decimal = false;
    while index < characters.len() {
        let character = characters[index];
        if let Some(digit) = digit_value(character, digits) {
            if seen_decimal {
                fraction.push((b'0' + digit) as char);
            } else {
                integer.push((b'0' + digit) as char);
                segment_length += 1;
            }
        } else if Some(character) == format.group_separator() {
            if seen_decimal || segment_length == 0 {
                return Err(NumberParseError::MisplacedGrouping);
            }
            group_segments.push(segment_length);
            segment_length = 0;
        } else if character == format.decimal_separator() {
            if seen_decimal {
                return Err(NumberParseError::MultipleDecimalSeparators { position: index });
            }
            if integer.is_empty() {
                return Err(NumberParseError::MissingIntegerDigits);
            }
            seen_decimal = true;
        } else {
            return Err(NumberParseError::InvalidDigit {
                character,
                position: index,
            });
        }
        index += 1;
    }
    if integer.is_empty() {
        return Err(NumberParseError::MissingIntegerDigits);
    }
    if seen_decimal && fraction.is_empty() {
        return Err(NumberParseError::MissingFractionDigits);
    }
    if !group_segments.is_empty() {
        group_segments.push(segment_length);
        let size = usize::from(format.grouping_size());
        let mut segments = group_segments.into_iter();
        let first = segments.next().unwrap_or(0);
        if first == 0 || first > size {
            return Err(NumberParseError::MisplacedGrouping);
        }
        if segments.any(|length| length != size) {
            return Err(NumberParseError::MisplacedGrouping);
        }
    }
    let mut numeric = String::new();
    if negative {
        numeric.push('-');
    }
    numeric.push_str(&integer);
    if seen_decimal {
        numeric.push('.');
        numeric.push_str(&fraction);
    }
    let value: f64 = numeric.parse().map_err(|_| NumberParseError::OutOfRange)?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(NumberParseError::OutOfRange)
    }
}

fn digit_value(character: char, digits: &[char; 10]) -> Option<u8> {
    digits
        .iter()
        .position(|digit| *digit == character)
        .map(|index| index as u8)
}
