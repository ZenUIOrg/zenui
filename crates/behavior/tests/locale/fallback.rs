//! locale 标签解析、回退与默认 provider。

use zenui_behavior::locale::{
    DatePattern, Locale, LocaleError, LocaleMatch, LocaleProvider, Month, TimePattern, Weekday,
};

#[test]
fn exact_tags_resolve_case_insensitively() {
    for (tag, locale) in [
        ("en-US", Locale::EnUs),
        ("EN-us", Locale::EnUs),
        ("zh-CN", Locale::ZhCn),
        ("ar-EG", Locale::ArEg),
    ] {
        let resolution = Locale::resolve(tag).expect("exact tag");
        assert_eq!(resolution.locale(), locale, "{tag}");
        assert_eq!(resolution.matched(), LocaleMatch::Exact, "{tag}");
    }
}

#[test]
fn bare_language_tags_report_the_language_default() {
    for (tag, locale) in [
        ("en", Locale::EnUs),
        ("zh", Locale::ZhCn),
        ("ar", Locale::ArEg),
    ] {
        let resolution = Locale::resolve(tag).expect("language tag");
        assert_eq!(resolution.locale(), locale, "{tag}");
        assert_eq!(resolution.matched(), LocaleMatch::LanguageDefault, "{tag}");
    }
}

#[test]
fn unsupported_regions_do_not_fall_back_to_another_region() {
    for tag in ["en-GB", "zh-TW", "ar-SA", "de-DE", "en-US-x-private"] {
        assert_eq!(
            Locale::resolve(tag),
            Err(LocaleError::Unsupported {
                tag: tag.to_owned()
            }),
            "{tag}"
        );
    }
}

#[test]
fn malformed_tags_are_explicit_errors() {
    for tag in ["", "en--US", "-en", "en-", "en_US", "e", "123", "english"] {
        let result = Locale::resolve(tag);
        assert!(result.is_err(), "{tag} must not resolve");
    }
    assert_eq!(Locale::resolve(""), Err(LocaleError::Empty));
    assert!(matches!(
        Locale::resolve("en_US"),
        Err(LocaleError::InvalidTag { .. })
    ));
    assert!(matches!(
        Locale::resolve("123"),
        Err(LocaleError::InvalidTag { .. })
    ));
}

#[test]
fn the_default_provider_is_en_us() {
    let provider = LocaleProvider::default();
    assert_eq!(provider.locale(), Locale::EnUs);
    assert_eq!(provider.date_pattern().text(), "M/d/yyyy");
    assert_eq!(provider.time_pattern().text(), "h:mm a");
    assert_eq!(provider.format_number(1234.5).expect("finite"), "1,234.5");
}

#[test]
fn for_tag_accepts_exact_tags_and_language_defaults() {
    assert_eq!(
        LocaleProvider::for_tag("zh-CN").expect("zh-CN").locale(),
        Locale::ZhCn
    );
    assert_eq!(
        LocaleProvider::for_tag("ar").expect("ar").locale(),
        Locale::ArEg
    );
    assert!(LocaleProvider::for_tag("en-GB").is_err());
}

#[test]
fn all_locale_tables_compile_and_expose_complete_names() {
    for locale in Locale::ALL {
        let provider = LocaleProvider::new(locale);
        assert_eq!(provider.locale(), locale);
        assert!(!provider.date_pattern().text().is_empty());
        assert!(!provider.time_pattern().text().is_empty());
        for month in Month::ALL {
            assert!(!provider.month_name(month).is_empty());
            assert!(!provider.month_abbreviated(month).is_empty());
        }
        for weekday in Weekday::ALL {
            assert!(!provider.weekday_name(weekday).is_empty());
            assert!(!provider.weekday_abbreviated(weekday).is_empty());
            assert!(!provider.weekday_narrow(weekday).is_empty());
        }
        let week = provider.weekdays_from_first_day();
        assert_eq!(week[0], provider.first_day_of_week());
        for pair in week.windows(2) {
            assert_eq!(pair[0].next(), pair[1]);
        }
    }
}

#[test]
fn an_app_can_override_date_and_time_patterns() {
    let provider = LocaleProvider::new(Locale::ZhCn)
        .with_date_pattern(DatePattern::parse("dd.MM.yyyy").expect("valid pattern"))
        .with_time_pattern(TimePattern::parse("HH:mm:ss").expect("valid pattern"));
    let date = zenui_behavior::locale::CivilDate::from_ymd(2026, 3, 8).expect("date");
    let time = zenui_behavior::locale::TimeOfDay::new(15, 5, 9).expect("time");
    assert_eq!(provider.format_date(date), "08.03.2026");
    assert_eq!(provider.format_time(time), "15:05:09");
    assert_eq!(provider.parse_date("08.03.2026"), Ok(date));
    assert_eq!(provider.parse_time("15:05:09"), Ok(time));
    // 名称与周起始仍来自 locale 表。
    assert_eq!(provider.first_day_of_week(), Weekday::Sunday);
    assert_eq!(provider.month_name(Month::March), "三月");
}

#[test]
fn invalid_patterns_are_rejected_at_construction() {
    assert!(DatePattern::parse("yyyy-MM").is_err());
    assert!(DatePattern::parse("HH:mm").is_err());
    assert!(DatePattern::parse("yyy-MM-dd").is_err());
    assert!(DatePattern::parse("yyyy-MM-dd ").is_err());
    assert!(DatePattern::parse("yyyy-MM-dd'").is_err());
    assert!(DatePattern::parse("yyyy-MM-dd").is_ok());
    assert!(TimePattern::parse("HH:mm").is_ok());
    assert!(TimePattern::parse("h:mm").is_err());
    assert!(TimePattern::parse("H:mm a").is_err());
    assert!(TimePattern::parse("HH:mm:ss").is_ok());
    assert!(TimePattern::parse("yyyy").is_err());
}

#[test]
fn month_and_weekday_names_are_region_specific() {
    let en = LocaleProvider::new(Locale::EnUs);
    let zh = LocaleProvider::new(Locale::ZhCn);
    let ar = LocaleProvider::new(Locale::ArEg);
    assert_eq!(en.month_name(Month::January), "January");
    assert_eq!(en.month_abbreviated(Month::January), "Jan");
    assert_eq!(zh.month_name(Month::January), "一月");
    assert_eq!(zh.month_abbreviated(Month::January), "1月");
    assert_eq!(ar.month_name(Month::January), "يناير");
    assert_eq!(en.weekday_name(Weekday::Sunday), "Sunday");
    assert_eq!(zh.weekday_name(Weekday::Sunday), "星期日");
    assert_eq!(zh.weekday_abbreviated(Weekday::Sunday), "周日");
    assert_eq!(ar.weekday_name(Weekday::Sunday), "الأحد");
    assert_eq!(ar.weekday_narrow(Weekday::Sunday), "ح");
}
