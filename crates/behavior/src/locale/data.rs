//! 签入仓库的 locale 表。
//!
//! 表是确定性的手写数据：月名、星期名、默认模式、周起始、数字分隔符与
//! 数字字形都随源码评审，不从系统 locale 或网络读取。表只覆盖当前支持的
//! 三个 locale；`Locale::resolve` 不会把未知区域悄悄映射到其它区域。

use super::Locale;
use super::civil::Weekday;

pub(super) struct LocaleData {
    pub(super) tag: &'static str,
    pub(super) first_day: Weekday,
    pub(super) date_pattern: &'static str,
    pub(super) time_pattern: &'static str,
    pub(super) date_time_separator: &'static str,
    pub(super) months_wide: [&'static str; 12],
    pub(super) months_abbreviated: [&'static str; 12],
    /// 周一到周日。
    pub(super) weekdays_wide: [&'static str; 7],
    pub(super) weekdays_abbreviated: [&'static str; 7],
    pub(super) weekdays_narrow: [&'static str; 7],
    pub(super) am: &'static str,
    pub(super) pm: &'static str,
    pub(super) decimal_separator: char,
    pub(super) group_separator: char,
    pub(super) grouping_size: u8,
    pub(super) digits: [char; 10],
}

const LATIN_DIGITS: [char; 10] = ['0', '1', '2', '3', '4', '5', '6', '7', '8', '9'];
const ARABIC_INDIC_DIGITS: [char; 10] = ['٠', '١', '٢', '٣', '٤', '٥', '٦', '٧', '٨', '٩'];

static EN_US: LocaleData = LocaleData {
    tag: "en-US",
    first_day: Weekday::Sunday,
    date_pattern: "M/d/yyyy",
    time_pattern: "h:mm a",
    date_time_separator: ", ",
    months_wide: [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ],
    months_abbreviated: [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ],
    weekdays_wide: [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ],
    weekdays_abbreviated: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
    weekdays_narrow: ["M", "T", "W", "T", "F", "S", "S"],
    am: "AM",
    pm: "PM",
    decimal_separator: '.',
    group_separator: ',',
    grouping_size: 3,
    digits: LATIN_DIGITS,
};

static ZH_CN: LocaleData = LocaleData {
    tag: "zh-CN",
    first_day: Weekday::Sunday,
    date_pattern: "yyyy/M/d",
    time_pattern: "HH:mm",
    date_time_separator: " ",
    months_wide: [
        "一月",
        "二月",
        "三月",
        "四月",
        "五月",
        "六月",
        "七月",
        "八月",
        "九月",
        "十月",
        "十一月",
        "十二月",
    ],
    months_abbreviated: [
        "1月", "2月", "3月", "4月", "5月", "6月", "7月", "8月", "9月", "10月", "11月", "12月",
    ],
    weekdays_wide: [
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
        "星期日",
    ],
    weekdays_abbreviated: ["周一", "周二", "周三", "周四", "周五", "周六", "周日"],
    weekdays_narrow: ["一", "二", "三", "四", "五", "六", "日"],
    am: "上午",
    pm: "下午",
    decimal_separator: '.',
    group_separator: ',',
    grouping_size: 3,
    digits: LATIN_DIGITS,
};

static AR_EG: LocaleData = LocaleData {
    tag: "ar-EG",
    first_day: Weekday::Saturday,
    date_pattern: "d/M/yyyy",
    time_pattern: "h:mm a",
    date_time_separator: "، ",
    months_wide: [
        "يناير",
        "فبراير",
        "مارس",
        "أبريل",
        "مايو",
        "يونيو",
        "يوليو",
        "أغسطس",
        "سبتمبر",
        "أكتوبر",
        "نوفمبر",
        "ديسمبر",
    ],
    months_abbreviated: [
        "يناير",
        "فبراير",
        "مارس",
        "أبريل",
        "مايو",
        "يونيو",
        "يوليو",
        "أغسطس",
        "سبتمبر",
        "أكتوبر",
        "نوفمبر",
        "ديسمبر",
    ],
    weekdays_wide: [
        "الاثنين",
        "الثلاثاء",
        "الأربعاء",
        "الخميس",
        "الجمعة",
        "السبت",
        "الأحد",
    ],
    weekdays_abbreviated: [
        "الاثنين",
        "الثلاثاء",
        "الأربعاء",
        "الخميس",
        "الجمعة",
        "السبت",
        "الأحد",
    ],
    weekdays_narrow: ["ن", "ث", "ر", "خ", "ج", "س", "ح"],
    am: "ص",
    pm: "م",
    decimal_separator: '٫',
    group_separator: '٬',
    grouping_size: 3,
    digits: ARABIC_INDIC_DIGITS,
};

pub(super) const fn data(locale: Locale) -> &'static LocaleData {
    match locale {
        Locale::EnUs => &EN_US,
        Locale::ZhCn => &ZH_CN,
        Locale::ArEg => &AR_EG,
    }
}

/// 把 ASCII 数字映射为 locale 数字字形；其它字符原样保留。
pub(super) fn localize_digits(text: &str, digits: &[char; 10]) -> String {
    text.chars()
        .map(|character| match character.to_digit(10) {
            Some(digit) => digits[digit as usize],
            None => character,
        })
        .collect()
}
