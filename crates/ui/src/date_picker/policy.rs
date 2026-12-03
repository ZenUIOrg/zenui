//! 日期选择器的文本策略：locale 模式优先，规范 ISO 兜底，非法文本拒绝。
//!
//! 解析是严格的：先去掉两端空白，空文本表示“清除日期”；随后按 locale 的
//! 日期模式解析（B18），失败时只接受 `YYYY-MM-DD` 形状的规范 ISO 日期
//! （四位年、两位月、两位日、ASCII 数字与 `-`）。部分日期、越界日期、
//! 尾随输入与其它形状都是无效文本；组件保留原文并显示错误，绝不截断、
//! 猜测或夹取成别的日期。

use zenui_behavior::locale::{CivilDate, LocaleProvider, Month};

/// 一次文本提交的解析结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParsedDate {
    /// 空文本：清除日期。
    Empty,
    /// 一个完整日期。
    Date(CivilDate),
    /// 非法文本：保留输入并报告错误。
    Invalid,
}

/// 按 locale 模式解析，失败时接受规范 ISO。
pub(crate) fn parse_typed(provider: &LocaleProvider, input: &str) -> ParsedDate {
    let text = input.trim();
    if text.is_empty() {
        return ParsedDate::Empty;
    }
    if let Ok(date) = provider.parse_date(text) {
        return ParsedDate::Date(date);
    }
    match parse_iso(text) {
        Some(date) => ParsedDate::Date(date),
        None => ParsedDate::Invalid,
    }
}

/// 格式化已提交日期；`None` 显示空文本。
pub(crate) fn format_date(provider: &LocaleProvider, date: Option<CivilDate>) -> String {
    date.map(|date| provider.format_date(date))
        .unwrap_or_default()
}

/// 严格的 `YYYY-MM-DD`：恰好 10 个 ASCII 字节，年 1–9999。
fn parse_iso(text: &str) -> Option<CivilDate> {
    let bytes = text.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year = text[..4].parse::<i32>().ok()?;
    let month = text[5..7].parse::<u8>().ok()?;
    let day = text[8..].parse::<u8>().ok()?;
    CivilDate::new(year, Month::from_number(month).ok()?, day).ok()
}

#[cfg(test)]
mod tests {
    use super::{ParsedDate, format_date, parse_typed};
    use zenui_behavior::locale::{CivilDate, Locale, LocaleProvider};

    fn date(year: i32, month: u8, day: u8) -> CivilDate {
        CivilDate::from_ymd(year, month, day).expect("test date")
    }

    fn en() -> LocaleProvider {
        LocaleProvider::new(Locale::EnUs)
    }

    #[test]
    fn the_locale_pattern_is_parsed_first() {
        assert_eq!(
            parse_typed(&en(), "3/14/2026"),
            ParsedDate::Date(date(2026, 3, 14))
        );
        assert_eq!(
            parse_typed(&en(), " 03/14/2026 "),
            ParsedDate::Date(date(2026, 3, 14)),
            "surrounding whitespace is trimmed"
        );
        assert_eq!(
            parse_typed(&en(), "2/29/2024"),
            ParsedDate::Date(date(2024, 2, 29))
        );
        assert_eq!(
            parse_typed(&LocaleProvider::new(Locale::ZhCn), "2026/3/14"),
            ParsedDate::Date(date(2026, 3, 14))
        );
        assert_eq!(
            parse_typed(&LocaleProvider::new(Locale::ArEg), "١٤/٣/٢٠٢٦"),
            ParsedDate::Date(date(2026, 3, 14)),
            "the locale digits and day-first pattern are honoured"
        );
    }

    #[test]
    fn canonical_iso_is_the_documented_fallback() {
        assert_eq!(
            parse_typed(&en(), "2026-03-14"),
            ParsedDate::Date(date(2026, 3, 14))
        );
        assert_eq!(
            parse_typed(&LocaleProvider::new(Locale::ZhCn), "2026-03-14"),
            ParsedDate::Date(date(2026, 3, 14)),
            "ISO is locale independent"
        );
    }

    #[test]
    fn partial_out_of_range_and_malformed_input_is_rejected() {
        for text in [
            "2026-3-4",
            "2026-03-4",
            "26-03-14",
            "2026/03/14",
            "2026-13-01",
            "2026-02-30",
            "2/29/2025",
            "3/32/2026",
            "tomorrow",
            "2026-03-14x",
            "٢٠٢٦-٠٣-١٤",
        ] {
            assert_eq!(
                parse_typed(&en(), text),
                ParsedDate::Invalid,
                "`{text}` must be rejected"
            );
        }
    }

    #[test]
    fn empty_text_means_clear() {
        assert_eq!(parse_typed(&en(), ""), ParsedDate::Empty);
        assert_eq!(parse_typed(&en(), "   "), ParsedDate::Empty);
    }

    #[test]
    fn formatting_uses_the_locale_pattern_and_digits() {
        assert_eq!(format_date(&en(), Some(date(2026, 3, 14))), "3/14/2026");
        assert_eq!(format_date(&en(), None), "");
        assert_eq!(
            format_date(&LocaleProvider::new(Locale::ArEg), Some(date(2026, 3, 14))),
            "١٤/٣/٢٠٢٦"
        );
    }
}
