//! 数字格式化与解析：分组、小数位、数字字形与显式错误。

use zenui_behavior::locale::{
    Locale, LocaleProvider, NumberFormat, NumberFormatError, NumberParseError,
};

fn en() -> LocaleProvider {
    LocaleProvider::new(Locale::EnUs)
}

#[test]
fn en_us_groups_thousands_and_trims_fraction_zeros() {
    let provider = en();
    assert_eq!(provider.format_number(0.0).expect("finite"), "0");
    assert_eq!(provider.format_number(-0.0).expect("finite"), "0");
    assert_eq!(
        provider.format_number(1_234_567.5).expect("finite"),
        "1,234,567.5"
    );
    assert_eq!(
        provider.format_number(-1_234.25).expect("finite"),
        "-1,234.25"
    );
    assert_eq!(provider.format_number(2.5).expect("finite"), "2.5");
    assert_eq!(provider.format_number(0.001).expect("finite"), "0.001");
    assert_eq!(
        provider.format_number(0.0001).expect("finite"),
        "0",
        "the default maximum of three fraction digits rounds away"
    );
}

#[test]
fn very_large_numbers_still_group() {
    let provider = en();
    assert_eq!(
        provider.format_number(1_234_567_890_123.0).expect("finite"),
        "1,234,567,890,123"
    );
    assert_eq!(
        provider.parse_number("1,234,567,890,123").expect("number"),
        1_234_567_890_123.0
    );
}

#[test]
fn zh_cn_uses_the_same_latin_separators() {
    let provider = LocaleProvider::new(Locale::ZhCn);
    assert_eq!(
        provider.format_number(1_234_567.5).expect("finite"),
        "1,234,567.5"
    );
    assert_eq!(
        provider.parse_number("1,234,567.5").expect("number"),
        1_234_567.5
    );
}

#[test]
fn ar_eg_uses_arabic_separators_and_digits() {
    let provider = LocaleProvider::new(Locale::ArEg);
    assert_eq!(
        provider.format_number(1_234_567.5).expect("finite"),
        "١٬٢٣٤٬٥٦٧٫٥"
    );
    assert_eq!(
        provider.parse_number("١٬٢٣٤٬٥٦٧٫٥").expect("number"),
        1_234_567.5
    );
    assert_eq!(provider.format_number(-123.0).expect("finite"), "-١٢٣");
    assert_eq!(provider.parse_number("-١٢٣").expect("number"), -123.0);
}

#[test]
fn ascii_digits_are_not_silently_accepted_in_ar_eg() {
    let provider = LocaleProvider::new(Locale::ArEg);
    assert_eq!(
        provider.parse_number("1,234.5"),
        Err(NumberParseError::InvalidDigit {
            character: '1',
            position: 0,
        })
    );
}

#[test]
fn parse_accepts_valid_grouping_and_signs() {
    let provider = en();
    assert_eq!(
        provider.parse_number("1,234,567.5").expect("number"),
        1_234_567.5
    );
    assert_eq!(
        provider.parse_number("1234567").expect("number"),
        1_234_567.0
    );
    assert_eq!(provider.parse_number("1,234").expect("number"), 1_234.0);
    assert_eq!(provider.parse_number("+12.5").expect("number"), 12.5);
    assert_eq!(provider.parse_number(" 1,234.5 ").expect("number"), 1_234.5);
    let negative_zero = provider.parse_number("-0").expect("number");
    assert!(negative_zero.is_sign_negative());
    assert_eq!(negative_zero, 0.0);
}

#[test]
fn malformed_numbers_are_explicit_errors() {
    let provider = en();
    assert_eq!(provider.parse_number(""), Err(NumberParseError::Empty));
    assert_eq!(provider.parse_number("   "), Err(NumberParseError::Empty));
    assert_eq!(
        provider.parse_number("abc"),
        Err(NumberParseError::InvalidDigit {
            character: 'a',
            position: 0,
        })
    );
    for input in ["1,23,456", "1234,567", "12,3456", "1,,234", ",123", "123,"] {
        assert_eq!(
            provider.parse_number(input),
            Err(NumberParseError::MisplacedGrouping),
            "{input}"
        );
    }
    assert_eq!(
        provider.parse_number("1.2.3"),
        Err(NumberParseError::MultipleDecimalSeparators { position: 3 })
    );
    assert_eq!(
        provider.parse_number("1."),
        Err(NumberParseError::MissingFractionDigits)
    );
    assert_eq!(
        provider.parse_number(".5"),
        Err(NumberParseError::MissingIntegerDigits)
    );
    assert_eq!(
        provider.parse_number("-"),
        Err(NumberParseError::MissingIntegerDigits)
    );
    assert_eq!(
        provider.parse_number("1 234"),
        Err(NumberParseError::InvalidDigit {
            character: ' ',
            position: 1,
        })
    );
    assert_eq!(
        provider.parse_number("1e3"),
        Err(NumberParseError::InvalidDigit {
            character: 'e',
            position: 1,
        })
    );
}

#[test]
fn numbers_beyond_the_finite_f64_range_are_rejected() {
    let provider = en();
    let huge = "9".repeat(400);
    assert_eq!(
        provider.parse_number(&huge),
        Err(NumberParseError::OutOfRange)
    );
}

#[test]
fn non_finite_values_are_rejected_at_formatting() {
    let provider = en();
    assert_eq!(
        provider.format_number(f64::NAN),
        Err(NumberFormatError::NotFinite)
    );
    assert_eq!(
        provider.format_number(f64::INFINITY),
        Err(NumberFormatError::NotFinite)
    );
    assert_eq!(
        provider.format_number(f64::NEG_INFINITY),
        Err(NumberFormatError::NotFinite)
    );
}

#[test]
fn an_app_can_fix_fraction_digits_and_disable_grouping() {
    let fixed = NumberFormat::new('.', Some(','), 3, 2, 2).expect("format");
    let provider = en().with_number_format(fixed);
    assert_eq!(provider.format_number(1.5).expect("finite"), "1.50");
    assert_eq!(provider.format_number(1.0).expect("finite"), "1.00");
    assert_eq!(provider.parse_number("1.50").expect("number"), 1.5);

    let ungrouped = NumberFormat::new('.', None, 0, 0, 2).expect("format");
    assert_eq!(ungrouped.group_separator(), None);
    assert_eq!(ungrouped.grouping_size(), 0);
    let provider = en().with_number_format(ungrouped);
    assert_eq!(
        provider.format_number(1_234_567.5).expect("finite"),
        "1234567.5"
    );
    assert_eq!(
        provider.parse_number("1,234"),
        Err(NumberParseError::InvalidDigit {
            character: ',',
            position: 1,
        })
    );
}

#[test]
fn invalid_number_formats_are_rejected_at_construction() {
    assert_eq!(
        NumberFormat::new('.', Some('.'), 3, 0, 3),
        Err(NumberFormatError::DuplicateSeparator)
    );
    assert!(matches!(
        NumberFormat::new('1', Some(','), 3, 0, 3),
        Err(NumberFormatError::InvalidSeparator { .. })
    ));
    assert!(matches!(
        NumberFormat::new('.', Some('-'), 3, 0, 3),
        Err(NumberFormatError::InvalidSeparator { .. })
    ));
    assert_eq!(
        NumberFormat::new('.', Some(','), 5, 0, 3),
        Err(NumberFormatError::GroupingSizeOutOfRange { size: 5 })
    );
    assert_eq!(
        NumberFormat::new('.', Some(','), 3, 3, 2),
        Err(NumberFormatError::FractionDigitsOutOfRange {
            minimum: 3,
            maximum: 2,
        })
    );
    assert_eq!(
        NumberFormat::new('.', Some(','), 3, 0, 16),
        Err(NumberFormatError::FractionDigitsOutOfRange {
            minimum: 0,
            maximum: 16,
        })
    );
}
