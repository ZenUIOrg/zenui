//! 日期与时间的格式化、解析、周起始与公历边界。

use zenui_behavior::locale::{
    CivilDate, DateParseError, Locale, LocaleProvider, Month, TimeOfDay, TimeParseError, Weekday,
    is_leap_year,
};

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("valid date")
}

fn time(hour: u8, minute: u8, second: u8) -> TimeOfDay {
    TimeOfDay::new(hour, minute, second).expect("valid time")
}

#[test]
fn en_us_formats_and_parses_dates() {
    let provider = LocaleProvider::new(Locale::EnUs);
    let value = date(2026, 3, 8);
    assert_eq!(provider.format_date(value), "3/8/2026");
    assert_eq!(provider.parse_date("3/8/2026"), Ok(value));
    assert_eq!(provider.parse_date("12/31/2026"), Ok(date(2026, 12, 31)));
    assert_eq!(
        provider.parse_date(" 3/8/2026 "),
        Ok(value),
        "leading and trailing whitespace is trimmed"
    );
}

#[test]
fn zh_cn_formats_and_parses_dates() {
    let provider = LocaleProvider::new(Locale::ZhCn);
    let value = date(2026, 3, 8);
    assert_eq!(provider.format_date(value), "2026/3/8");
    assert_eq!(provider.parse_date("2026/3/8"), Ok(value));
    assert_eq!(provider.parse_date("2026/12/31"), Ok(date(2026, 12, 31)));
}

#[test]
fn ar_eg_formats_dates_with_arabic_indic_digits() {
    let provider = LocaleProvider::new(Locale::ArEg);
    let value = date(2026, 3, 8);
    assert_eq!(provider.format_date(value), "٨/٣/٢٠٢٦");
    assert_eq!(provider.parse_date("٨/٣/٢٠٢٦"), Ok(value));
}

#[test]
fn en_us_formats_and_parses_times() {
    let provider = LocaleProvider::new(Locale::EnUs);
    assert_eq!(provider.format_time(time(15, 5, 0)), "3:05 PM");
    assert_eq!(provider.format_time(time(0, 0, 0)), "12:00 AM");
    assert_eq!(provider.format_time(time(12, 0, 0)), "12:00 PM");
    assert_eq!(provider.parse_time("3:05 PM"), Ok(time(15, 5, 0)));
    assert_eq!(provider.parse_time("12:00 AM"), Ok(time(0, 0, 0)));
    assert_eq!(provider.parse_time("12:00 PM"), Ok(time(12, 0, 0)));
    assert_eq!(provider.parse_time("11:59 PM"), Ok(time(23, 59, 0)));
}

#[test]
fn zh_cn_formats_and_parses_times_in_24_hours() {
    let provider = LocaleProvider::new(Locale::ZhCn);
    assert_eq!(provider.format_time(time(15, 5, 0)), "15:05");
    assert_eq!(provider.format_time(time(0, 0, 0)), "00:00");
    assert_eq!(provider.parse_time("15:05"), Ok(time(15, 5, 0)));
    assert_eq!(provider.parse_time("00:00"), Ok(time(0, 0, 0)));
    assert_eq!(provider.parse_time("23:59"), Ok(time(23, 59, 0)));
}

#[test]
fn ar_eg_formats_and_parses_times_with_arabic_day_periods() {
    let provider = LocaleProvider::new(Locale::ArEg);
    assert_eq!(provider.format_time(time(15, 5, 0)), "٣:٠٥ م");
    assert_eq!(provider.parse_time("٣:٠٥ م"), Ok(time(15, 5, 0)));
    assert_eq!(provider.parse_time("١٢:٠٠ ص"), Ok(time(0, 0, 0)));
    assert_eq!(provider.format_time(time(0, 0, 0)), "١٢:٠٠ ص");
}

#[test]
fn date_time_uses_the_locale_separator() {
    let value = date(2026, 3, 8);
    let moment = time(15, 5, 0);
    assert_eq!(
        LocaleProvider::new(Locale::EnUs).format_date_time(value, moment),
        "3/8/2026, 3:05 PM"
    );
    assert_eq!(
        LocaleProvider::new(Locale::ZhCn).format_date_time(value, moment),
        "2026/3/8 15:05"
    );
    assert_eq!(
        LocaleProvider::new(Locale::ArEg).format_date_time(value, moment),
        "٨/٣/٢٠٢٦، ٣:٠٥ م"
    );
}

#[test]
fn week_start_is_locale_specific() {
    assert_eq!(
        LocaleProvider::new(Locale::EnUs).first_day_of_week(),
        Weekday::Sunday
    );
    assert_eq!(
        LocaleProvider::new(Locale::ZhCn).first_day_of_week(),
        Weekday::Sunday
    );
    assert_eq!(
        LocaleProvider::new(Locale::ArEg).first_day_of_week(),
        Weekday::Saturday
    );
    assert_eq!(
        LocaleProvider::new(Locale::ArEg).weekdays_from_first_day(),
        [
            Weekday::Saturday,
            Weekday::Sunday,
            Weekday::Monday,
            Weekday::Tuesday,
            Weekday::Wednesday,
            Weekday::Thursday,
            Weekday::Friday,
        ]
    );
    assert_eq!(Weekday::Sunday.offset_from(Weekday::Saturday), 1);
    assert_eq!(Weekday::Saturday.offset_from(Weekday::Saturday), 0);
    assert_eq!(Weekday::Friday.offset_from(Weekday::Saturday), 6);
}

#[test]
fn weekday_is_derived_from_the_epoch() {
    assert_eq!(date(1970, 1, 1).weekday(), Weekday::Thursday);
    assert_eq!(date(1969, 12, 31).weekday(), Weekday::Wednesday);
    assert_eq!(date(2026, 3, 8).weekday(), Weekday::Sunday);
    assert_eq!(date(2024, 2, 29).weekday(), Weekday::Thursday);
}

#[test]
fn extreme_epoch_days_are_rejected_without_wrapping() {
    for days in [i64::MAX, i64::MIN, i64::MAX / 2, i64::MIN / 2] {
        assert_eq!(
            CivilDate::from_epoch_days(days),
            Err(zenui_behavior::locale::DateError::EpochOutOfRange { days })
        );
    }
}

#[test]
fn epoch_days_round_trip_across_the_epoch() {
    assert_eq!(date(1970, 1, 1).to_epoch_days(), 0);
    assert_eq!(date(1969, 12, 31).to_epoch_days(), -1);
    for (year, month, day) in [
        (1, 1, 1),
        (1582, 10, 15),
        (1969, 7, 20),
        (2000, 2, 29),
        (2026, 3, 8),
        (9999, 12, 31),
    ] {
        let value = date(year, month, day);
        assert_eq!(CivilDate::from_epoch_days(value.to_epoch_days()), Ok(value));
    }
}

#[test]
fn checked_add_days_crosses_months_years_and_leap_days() {
    assert_eq!(
        date(2024, 2, 28).checked_add_days(1),
        Some(date(2024, 2, 29))
    );
    assert_eq!(
        date(2024, 2, 29).checked_add_days(1),
        Some(date(2024, 3, 1))
    );
    assert_eq!(
        date(2023, 2, 28).checked_add_days(1),
        Some(date(2023, 3, 1))
    );
    assert_eq!(
        date(2026, 1, 1).checked_add_days(-1),
        Some(date(2025, 12, 31))
    );
    assert_eq!(date(9999, 12, 31).checked_add_days(1), None);
    assert_eq!(date(1, 1, 1).checked_add_days(-1), None);
}

#[test]
fn leap_years_follow_the_gregorian_rule() {
    assert!(is_leap_year(2000));
    assert!(is_leap_year(2024));
    assert!(!is_leap_year(1900));
    assert!(!is_leap_year(2023));
    assert_eq!(Month::February.days_in(2024), 29);
    assert_eq!(Month::February.days_in(1900), 28);
    assert_eq!(Month::April.days_in(2026), 30);
    assert_eq!(Month::December.days_in(2026), 31);
    assert_eq!(Month::January.next(), Month::February);
    assert_eq!(Month::January.previous(), Month::December);
}

#[test]
fn invalid_dates_are_explicit_errors() {
    let provider = LocaleProvider::new(Locale::EnUs);
    assert_eq!(
        provider.parse_date("2/29/2023"),
        Err(DateParseError::DayOutOfRange {
            year: 2023,
            month: 2,
            day: 29,
        })
    );
    assert_eq!(
        provider.parse_date("2/29/2024"),
        Ok(date(2024, 2, 29)),
        "2024 is a leap year"
    );
    let zh = LocaleProvider::new(Locale::ZhCn);
    assert_eq!(
        zh.parse_date("2026/13/1"),
        Err(DateParseError::MonthOutOfRange { month: 13 })
    );
    assert_eq!(
        zh.parse_date("2026/2/30"),
        Err(DateParseError::DayOutOfRange {
            year: 2026,
            month: 2,
            day: 30,
        })
    );
    assert_eq!(
        zh.parse_date("0000/1/1"),
        Err(DateParseError::YearOutOfRange { year: 0 })
    );
}

#[test]
fn partial_and_trailing_date_input_is_rejected() {
    let zh = LocaleProvider::new(Locale::ZhCn);
    assert_eq!(zh.parse_date("2026/2"), Err(DateParseError::UnexpectedEnd));
    assert!(matches!(
        zh.parse_date("2026/2/"),
        Err(DateParseError::ExpectedDigits { .. })
    ));
    assert_eq!(
        zh.parse_date("2026/2/1x"),
        Err(DateParseError::TrailingInput {
            rest: "x".to_owned()
        })
    );
    assert_eq!(zh.parse_date("   "), Err(DateParseError::Empty));
    assert!(matches!(
        zh.parse_date("abc"),
        Err(DateParseError::ExpectedDigits { .. })
    ));
    assert!(matches!(
        zh.parse_date("2026-2-1"),
        Err(DateParseError::LiteralMismatch { .. })
    ));
}

#[test]
fn digits_are_strict_to_the_resolved_locale() {
    let zh = LocaleProvider::new(Locale::ZhCn);
    assert!(matches!(
        zh.parse_date("٢٠٢٦/٢/١"),
        Err(DateParseError::ExpectedDigits { .. })
    ));
    let ar = LocaleProvider::new(Locale::ArEg);
    assert!(matches!(
        ar.parse_date("1/2/2026"),
        Err(DateParseError::ExpectedDigits { .. })
    ));
}

#[test]
fn invalid_times_are_explicit_errors() {
    let en = LocaleProvider::new(Locale::EnUs);
    assert_eq!(
        en.parse_time("13:00 PM"),
        Err(TimeParseError::HourOutOfRange { hour: 13 })
    );
    assert_eq!(
        en.parse_time("0:00 AM"),
        Err(TimeParseError::HourOutOfRange { hour: 0 })
    );
    assert!(matches!(
        en.parse_time("3:05 XM"),
        Err(TimeParseError::DayPeriodMismatch { .. })
    ));
    assert_eq!(
        en.parse_time("3:05 PM!"),
        Err(TimeParseError::TrailingInput {
            rest: "!".to_owned()
        })
    );
    let zh = LocaleProvider::new(Locale::ZhCn);
    assert_eq!(
        zh.parse_time("24:00"),
        Err(TimeParseError::HourOutOfRange { hour: 24 })
    );
    assert_eq!(
        zh.parse_time("23:60"),
        Err(TimeParseError::MinuteOutOfRange { minute: 60 })
    );
    assert!(matches!(
        zh.parse_time("9:05"),
        Err(TimeParseError::IncompleteField { .. })
    ));
    assert!(matches!(
        zh.parse_time("23:5"),
        Err(TimeParseError::IncompleteField { .. })
    ));
}

#[test]
fn cjk_literals_format_and_parse() {
    let provider = LocaleProvider::new(Locale::ZhCn).with_date_pattern(
        zenui_behavior::locale::DatePattern::parse("yyyy年M月d日").expect("pattern"),
    );
    let value = date(2026, 3, 8);
    assert_eq!(provider.format_date(value), "2026年3月8日");
    assert_eq!(provider.parse_date("2026年3月8日"), Ok(value));
    assert!(matches!(
        provider.parse_date("2026年3月8"),
        Err(DateParseError::UnexpectedEnd)
    ));
}

#[test]
fn quoted_literals_are_supported() {
    let provider = LocaleProvider::new(Locale::EnUs).with_date_pattern(
        zenui_behavior::locale::DatePattern::parse("dd'/'MM'/'yyyy").expect("pattern"),
    );
    let value = date(2026, 3, 8);
    assert_eq!(provider.format_date(value), "08/03/2026");
    assert_eq!(provider.parse_date("08/03/2026"), Ok(value));
}
