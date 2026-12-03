//! 数字输入的文本策略：规范十进制与可选的 locale 格式。
//!
//! 默认策略是 locale 无关的规范十进制：ASCII 数字、可选正负号、`.` 作为
//! 小数点、没有分组与指数写法。数值模型始终是 `f64`；规范文本只是它在
//! 编辑框中的确定性表示。应用显式提供 [`LocaleProvider`] 时，显示与解析
//! 改用该 locale 的数字字形、分组与小数分隔符，并把小数位上限放宽到
//! 该 provider 允许的最大 15 位，避免默认 0–3 位显示格式在提交时静默
//! 舍入；需要更多小数位的值应使用默认规范十进制。
//!
//! 两条策略都拒绝非有限值；规范策略额外拒绝指数写法与 locale 分组，
//! locale 策略沿用 B18 的严格解析错误。

use zenui_behavior::locale::{LocaleProvider, NumberFormat};

/// 一次文本解析的结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NumberParse {
    /// 去掉两端空白后为空。
    Empty,
    /// 解析出的有限数值。
    Value(f64),
    /// 不是该策略接受的数字文本。
    Invalid,
}

/// 数字输入的文本策略。
#[derive(Clone, Debug)]
pub(crate) enum NumberPolicy {
    /// ASCII 规范十进制，无分组。
    Canonical,
    /// locale 的数字字形、分隔符与分组。
    Locale(LocaleProvider),
}

impl NumberPolicy {
    /// 按策略格式化一个有限数值。
    pub(crate) fn format(&self, value: f64) -> String {
        if !value.is_finite() {
            return String::new();
        }
        match self {
            Self::Canonical => format_canonical(value),
            Self::Locale(provider) => editing_provider(provider)
                .format_number(value)
                .unwrap_or_else(|_| format_canonical(value)),
        }
    }

    /// 按策略解析文本；空输入不是错误。
    pub(crate) fn parse(&self, text: &str) -> NumberParse {
        match self {
            Self::Canonical => match parse_canonical(text) {
                Ok(None) => NumberParse::Empty,
                Ok(Some(value)) => NumberParse::Value(value),
                Err(()) => NumberParse::Invalid,
            },
            Self::Locale(provider) => {
                if text.trim().is_empty() {
                    return NumberParse::Empty;
                }
                match editing_provider(provider).parse_number(text) {
                    Ok(value) if value.is_finite() => NumberParse::Value(value),
                    _ => NumberParse::Invalid,
                }
            }
        }
    }
}

/// 规范十进制文本：去掉浮点噪声与负零，不使用指数写法。
fn format_canonical(value: f64) -> String {
    if value == 0.0 {
        return String::from("0");
    }
    format!("{value}")
}

/// 严格解析规范十进制：`[+-]digits[.digits]`，不接受指数、分组与 Unicode
/// 数字。空输入返回 `Ok(None)`。
fn parse_canonical(text: &str) -> Result<Option<f64>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bytes = text.as_bytes();
    let mut index = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        index = 1;
    }
    let integer_start = index;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    if index == integer_start {
        return Err(());
    }
    if let Some(byte) = bytes.get(index) {
        if *byte != b'.' {
            return Err(());
        }
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == fraction_start || index != bytes.len() {
            return Err(());
        }
    }
    let value: f64 = text.parse().map_err(|_| ())?;
    if value.is_finite() {
        Ok(Some(value))
    } else {
        Err(())
    }
}

/// 编辑格式：保留 locale 的分隔符与分组，但把小数位放宽到 f64 往返范围。
///
/// 表默认的 0–3 位小数适合只读显示；输入在提交时按显示文本回写，若沿用
/// 默认上限就会静默舍入大于 3 位小数的值。
fn editing_provider(provider: &LocaleProvider) -> LocaleProvider {
    let format = provider.number_format();
    let editing = NumberFormat::new(
        format.decimal_separator(),
        format.group_separator(),
        format.grouping_size(),
        0,
        NumberFormat::MAX_FRACTION_DIGITS,
    )
    .expect("editing number format keeps the locale's valid separators");
    provider.clone().with_number_format(editing)
}

#[cfg(test)]
mod tests {
    use zenui_behavior::locale::{Locale, LocaleProvider, NumberFormat};

    use super::{NumberParse, NumberPolicy};

    #[test]
    fn canonical_format_is_round_trip_ascii_without_grouping() {
        let policy = NumberPolicy::Canonical;
        for value in [0.0, -0.0, 1.0, -1.5, 1_234_567.5, 0.000_001, 1e20] {
            let text = policy.format(value);
            assert!(!text.contains('e'), "no exponent: {text}");
            assert!(!text.contains(','), "no grouping: {text}");
            assert_eq!(policy.parse(&text), NumberParse::Value(value));
        }
        assert_eq!(policy.format(-0.0), "0");
        assert_eq!(policy.format(0.25), "0.25");
        assert_eq!(policy.format(7.0), "7");
    }

    #[test]
    fn canonical_parse_rejects_non_decimal_forms() {
        let policy = NumberPolicy::Canonical;
        assert_eq!(policy.parse(""), NumberParse::Empty);
        assert_eq!(policy.parse("   "), NumberParse::Empty);
        assert_eq!(policy.parse(" 12 "), NumberParse::Value(12.0));
        assert_eq!(policy.parse("+12"), NumberParse::Value(12.0));
        assert_eq!(policy.parse("-0.5"), NumberParse::Value(-0.5));
        assert_eq!(policy.parse("007"), NumberParse::Value(7.0));
        for text in [
            ".5", "5.", "1e3", "NaN", "inf", "-inf", "1,234.5", "1.2.3", "--1", "+-1", "１２",
            "0x10", " 1 2 ", "1 2",
        ] {
            assert_eq!(policy.parse(text), NumberParse::Invalid, "{text:?}");
        }
    }

    #[test]
    fn locale_policy_uses_localized_digits_and_separators() {
        let provider = LocaleProvider::new(Locale::ArEg);
        let policy = NumberPolicy::Locale(provider);
        let text = policy.format(1_234_567.5);
        assert_eq!(text, "١٬٢٣٤٬٥٦٧٫٥");
        assert_eq!(policy.parse(&text), NumberParse::Value(1_234_567.5));
        assert_eq!(policy.parse("1,234.5"), NumberParse::Invalid);
        assert_eq!(policy.parse(""), NumberParse::Empty);
    }

    #[test]
    fn locale_policy_keeps_precision_beyond_the_display_default() {
        let provider = LocaleProvider::new(Locale::EnUs);
        let policy = NumberPolicy::Locale(provider);
        assert_eq!(policy.format(1.234_567_8), "1.2345678");
        assert_eq!(policy.parse("1.2345678"), NumberParse::Value(1.234_567_8));
    }

    #[test]
    fn a_custom_locale_format_overrides_grouping_and_fraction_digits() {
        let provider = LocaleProvider::new(Locale::EnUs)
            .with_number_format(NumberFormat::new('.', None, 0, 0, 15).expect("valid format"));
        let policy = NumberPolicy::Locale(provider);
        assert_eq!(policy.format(1234.5), "1234.5");
        assert_eq!(policy.parse("1234.5"), NumberParse::Value(1234.5));
        assert_eq!(policy.parse("1,234.5"), NumberParse::Invalid);
    }
}
