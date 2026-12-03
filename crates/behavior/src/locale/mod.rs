//! 日期、时间与数字的 locale/格式化契约。
//!
//! DatePicker、Calendar 与 NumberInput 等组件通过同一个 [`LocaleProvider`]
//! 获得默认模式、名称、周起始、数字分隔符与解析规则；组件不读取系统
//! locale，也不在内部写死区域格式。公共规范路径是
//! `zenui::ui::behavior::locale`。公历年月、六周日历网格与 ISO 周编号是
//! 纯日期运算，位于 [`calendar`] 子模块，不读取 locale 或系统时钟。
//!
//! # 支持范围与回退
//!
//! [`Locale`] 是封闭集合：`en-US`、`zh-CN` 与 `ar-EG`。标签按 BCP 47 形状
//! 校验，大小写不敏感。解析规则是显式的：
//!
//! - 完整标签命中表中的项（例如 `zh-CN`）→ [`LocaleMatch::Exact`]；
//! - 只有语言子标签（`en`、`zh`、`ar`）→ 该语言唯一登记的区域，并报告
//!   [`LocaleMatch::LanguageDefault`]，调用方可以选择拒绝；
//! - 其它完整标签（例如 `en-GB`）→ [`LocaleError::Unsupported`]，不会静默
//!   换成 `en-US`；
//! - [`LocaleProvider::default`] 显式是 `en-US`，只用于调用方没有提供任何
//!   locale 的场景。
//!
//! # 表与默认值
//!
//! 月名、星期名、模式、周起始、数字分隔符与数字字形都签入本模块的数据表；
//! 正确性不依赖操作系统 locale、网络或运行时环境。应用可以覆盖日期/时间
//! 模式与数字格式（分组、小数位），名称与周起始仍来自 locale 表。
//!
//! # 时区策略
//!
//! provider 不读取系统时区，也不带时区数据库。格式化一个瞬时时间时，调用
//! 方显式给出 [`UtcOffset`]（[`ZonedDateTime`]），墙钟日期与时间由该偏移
//! 决定；夏令时切换就是切换前后使用不同偏移。由墙钟时间反推瞬时时间只在
//! 固定偏移下无歧义；回拨重复的小时由调用方决定采用哪个偏移，provider
//! 不猜测。

pub mod calendar;
mod civil;
mod data;
mod number;
mod parse;
mod pattern;

use std::fmt;

pub use civil::{
    CivilDate, DateError, DateTimeError, Instant, Month, OffsetError, TimeError, TimeOfDay,
    UtcOffset, Weekday, ZonedDateTime, is_leap_year,
};
use data::data;
pub use number::{NumberFormat, NumberFormatError, NumberParseError};
pub use parse::{DateParseError, TimeParseError};
pub use pattern::{DatePattern, PatternError, PatternField, TimePattern};

/// 支持的 locale。
///
/// 区域是格式的一部分：`en-US` 与 `zh-CN` 用不同的日期顺序，`ar-EG` 使用
/// 星期六作为一周起始与阿拉伯-印度数字字形。`Locale::resolve` 从标签得到
/// 本类型；完整但未登记的区域返回显式错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Locale {
    /// 美式英语（`en-US`）。
    EnUs,
    /// 简体中文（`zh-CN`）。
    ZhCn,
    /// 埃及阿拉伯语（`ar-EG`），RTL。
    ArEg,
}

impl Locale {
    /// 全部支持的 locale。
    pub const ALL: [Locale; 3] = [Locale::EnUs, Locale::ZhCn, Locale::ArEg];

    /// 规范标签，例如 `en-US`。
    pub const fn tag(self) -> &'static str {
        data(self).tag
    }

    /// 解析 locale 标签并报告匹配方式。
    ///
    /// 标签按 BCP 47 形状校验（语言 2–8 个字母，其余子标签 1–8 个字母或
    /// 数字，以 `-` 分隔），大小写不敏感。只有完整标签或单一语言标签会命中；
    /// 未登记的完整区域是显式错误，不回退到同语言的其它区域。
    ///
    /// # Errors
    ///
    /// 空标签、形状错误返回 [`LocaleError::InvalidTag`]；形状正确但没有登记
    /// 返回 [`LocaleError::Unsupported`]。
    pub fn resolve(tag: &str) -> Result<LocaleResolution, LocaleError> {
        if tag.is_empty() {
            return Err(LocaleError::Empty);
        }
        let subtags: Vec<&str> = tag.split('-').collect();
        let shape_valid = tag.len() <= 35
            && subtags.iter().all(|subtag| {
                !subtag.is_empty()
                    && subtag.len() <= 8
                    && subtag.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
            && subtags[0].len() >= 2
            && subtags[0].len() <= 8
            && subtags[0].bytes().all(|byte| byte.is_ascii_alphabetic());
        if !shape_valid {
            return Err(LocaleError::InvalidTag {
                tag: tag.to_owned(),
            });
        }
        if subtags.len() == 2
            && subtags[1].len() == 2
            && subtags[1].bytes().all(|byte| byte.is_ascii_alphabetic())
        {
            for locale in Self::ALL {
                if locale.tag().eq_ignore_ascii_case(tag) {
                    return Ok(LocaleResolution {
                        locale,
                        matched: LocaleMatch::Exact,
                    });
                }
            }
        }
        if subtags.len() == 1 {
            let locale = match subtags[0].to_ascii_lowercase().as_str() {
                "en" => Some(Self::EnUs),
                "zh" => Some(Self::ZhCn),
                "ar" => Some(Self::ArEg),
                _ => None,
            };
            if let Some(locale) = locale {
                return Ok(LocaleResolution {
                    locale,
                    matched: LocaleMatch::LanguageDefault,
                });
            }
        }
        Err(LocaleError::Unsupported {
            tag: tag.to_owned(),
        })
    }

    /// 该 locale 的一周起始。
    pub const fn first_day_of_week(self) -> Weekday {
        data(self).first_day
    }

    /// 月份的完整名称。
    pub fn month_name(self, month: Month) -> &'static str {
        data(self).months_wide[usize::from(month.number() - 1)]
    }

    /// 月份的缩写。
    pub fn month_abbreviated(self, month: Month) -> &'static str {
        data(self).months_abbreviated[usize::from(month.number() - 1)]
    }

    /// 星期的完整名称。
    pub fn weekday_name(self, weekday: Weekday) -> &'static str {
        data(self).weekdays_wide[weekday.monday_index()]
    }

    /// 星期的缩写。
    pub fn weekday_abbreviated(self, weekday: Weekday) -> &'static str {
        data(self).weekdays_abbreviated[weekday.monday_index()]
    }

    /// 星期的窄名称，用于日历列头。
    pub fn weekday_narrow(self, weekday: Weekday) -> &'static str {
        data(self).weekdays_narrow[weekday.monday_index()]
    }
}

/// locale 标签的匹配方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocaleMatch {
    /// 完整标签命中。
    Exact,
    /// 只有语言标签，命中该语言唯一登记的区域。
    LanguageDefault,
}

/// [`Locale::resolve`] 的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocaleResolution {
    locale: Locale,
    matched: LocaleMatch,
}

impl LocaleResolution {
    /// 解析出的 locale。
    pub const fn locale(self) -> Locale {
        self.locale
    }

    /// 匹配方式；要求区域精确的调用方可以拒绝 [`LocaleMatch::LanguageDefault`]。
    pub const fn matched(self) -> LocaleMatch {
        self.matched
    }
}

/// locale 标签解析失败。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocaleError {
    /// 标签为空。
    Empty,
    /// 标签形状不合法。
    InvalidTag {
        /// 调用方给出的原文。
        tag: String,
    },
    /// 标签形状合法，但没有登记对应 locale。
    Unsupported {
        /// 调用方给出的原文。
        tag: String,
    },
}

impl fmt::Display for LocaleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => formatter.write_str("locale tag is empty"),
            Self::InvalidTag { tag } => {
                write!(formatter, "`{tag}` is not a well-formed locale tag")
            }
            Self::Unsupported { tag } => write!(
                formatter,
                "locale `{tag}` is not supported; supported tags are en-US, zh-CN and ar-EG \
                 (the bare languages en, zh and ar resolve to those regions)"
            ),
        }
    }
}

impl std::error::Error for LocaleError {}

/// 日期、时间与数字的格式化与解析入口。
///
/// provider 是值类型：组件接收一个 provider 并只通过它格式化/解析，测试
/// 构造同一个 provider 断言相同输出。默认模式与数字格式来自 [`Locale`]；
/// `with_*` 方法用于应用覆盖。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocaleProvider {
    locale: Locale,
    date_pattern: DatePattern,
    time_pattern: TimePattern,
    number_format: NumberFormat,
}

impl LocaleProvider {
    /// 按 locale 表的默认模式与数字格式构造。
    ///
    /// 表中模式与数字格式在 crate 测试里逐个编译，这里的 expect 只在表被
    /// 改坏时触发。
    pub fn new(locale: Locale) -> Self {
        let entry = data(locale);
        let date_pattern =
            DatePattern::parse(entry.date_pattern).expect("locale date pattern is valid");
        let time_pattern =
            TimePattern::parse(entry.time_pattern).expect("locale time pattern is valid");
        let number_format = NumberFormat::new(
            entry.decimal_separator,
            Some(entry.group_separator),
            entry.grouping_size,
            0,
            3,
        )
        .expect("locale number format is valid");
        Self {
            locale,
            date_pattern,
            time_pattern,
            number_format,
        }
    }

    /// 解析标签并构造 provider；单一语言标签回退到语言默认区域。
    ///
    /// # Errors
    ///
    /// 标签形状错误或没有登记时返回 [`LocaleError`]。
    pub fn for_tag(tag: &str) -> Result<Self, LocaleError> {
        Ok(Self::new(Locale::resolve(tag)?.locale()))
    }

    /// provider 使用的 locale。
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// 当前日期模式。
    pub fn date_pattern(&self) -> &DatePattern {
        &self.date_pattern
    }

    /// 当前时间模式。
    pub fn time_pattern(&self) -> &TimePattern {
        &self.time_pattern
    }

    /// 当前数字格式。
    pub fn number_format(&self) -> &NumberFormat {
        &self.number_format
    }

    /// 应用覆盖日期模式；名称与周起始仍来自 locale 表。
    pub fn with_date_pattern(mut self, pattern: DatePattern) -> Self {
        self.date_pattern = pattern;
        self
    }

    /// 应用覆盖时间模式。
    pub fn with_time_pattern(mut self, pattern: TimePattern) -> Self {
        self.time_pattern = pattern;
        self
    }

    /// 应用覆盖数字格式。
    pub fn with_number_format(mut self, format: NumberFormat) -> Self {
        self.number_format = format;
        self
    }

    /// 该 locale 的一周起始。
    pub const fn first_day_of_week(&self) -> Weekday {
        self.locale.first_day_of_week()
    }

    /// 从一周起始开始的七个星期，用于日历列头。
    pub fn weekdays_from_first_day(&self) -> [Weekday; 7] {
        let mut weekdays = [self.first_day_of_week(); 7];
        let mut current = self.first_day_of_week();
        for slot in &mut weekdays {
            *slot = current;
            current = current.next();
        }
        weekdays
    }

    /// 月份的完整名称。
    pub fn month_name(&self, month: Month) -> &'static str {
        self.locale.month_name(month)
    }

    /// 月份的缩写。
    pub fn month_abbreviated(&self, month: Month) -> &'static str {
        self.locale.month_abbreviated(month)
    }

    /// 星期的完整名称。
    pub fn weekday_name(&self, weekday: Weekday) -> &'static str {
        self.locale.weekday_name(weekday)
    }

    /// 星期的缩写。
    pub fn weekday_abbreviated(&self, weekday: Weekday) -> &'static str {
        self.locale.weekday_abbreviated(weekday)
    }

    /// 星期的窄名称。
    pub fn weekday_narrow(&self, weekday: Weekday) -> &'static str {
        self.locale.weekday_narrow(weekday)
    }

    /// 把文本中的 ASCII 数字映射为该 locale 的数字字形；其它字符原样保留。
    ///
    /// 日历等按部分格式化数字的调用方用它保持与 [`Self::format_date`] 相同的
    /// 字形，而不经过分组或小数规则。
    pub fn localize_digits(&self, text: &str) -> String {
        data::localize_digits(text, &data(self.locale).digits)
    }

    /// 按日期模式格式化日期，数字使用 locale 字形。
    pub fn format_date(&self, date: CivilDate) -> String {
        let ascii = pattern::format_date(&self.date_pattern, date);
        data::localize_digits(&ascii, &data(self.locale).digits)
    }

    /// 按时间模式格式化时间，数字使用 locale 字形。
    pub fn format_time(&self, time: TimeOfDay) -> String {
        let entry = data(self.locale);
        let ascii = pattern::format_time(&self.time_pattern, time, entry.am, entry.pm);
        data::localize_digits(&ascii, &entry.digits)
    }

    /// 按 locale 的日期、时间模式与分隔符格式化日期时间。
    pub fn format_date_time(&self, date: CivilDate, time: TimeOfDay) -> String {
        let mut out = self.format_date(date);
        out.push_str(data(self.locale).date_time_separator);
        out.push_str(&self.format_time(time));
        out
    }

    /// 按显式偏移格式化瞬时时间；provider 不读取系统时区。
    pub fn format_zoned(&self, zoned: ZonedDateTime) -> String {
        self.format_date_time(zoned.date(), zoned.time())
    }

    /// 按日期模式解析日期。
    ///
    /// # Errors
    ///
    /// 语法不匹配、部分日期、越界日期或尾随输入返回 [`DateParseError`]。
    pub fn parse_date(&self, input: &str) -> Result<CivilDate, DateParseError> {
        parse::parse_date(&self.date_pattern, input, &data(self.locale).digits)
    }

    /// 按时间模式解析时间。
    ///
    /// # Errors
    ///
    /// 语法不匹配、越界时段、上午/下午标记不匹配或尾随输入返回
    /// [`TimeParseError`]。
    pub fn parse_time(&self, input: &str) -> Result<TimeOfDay, TimeParseError> {
        let entry = data(self.locale);
        parse::parse_time(&self.time_pattern, input, &entry.digits, entry.am, entry.pm)
    }

    /// 按数字格式格式化有限数值。
    ///
    /// # Errors
    ///
    /// NaN 与无穷大返回 [`NumberFormatError::NotFinite`]。
    pub fn format_number(&self, value: f64) -> Result<String, NumberFormatError> {
        number::format(&self.number_format, value, &data(self.locale).digits)
    }

    /// 按数字格式解析数值。
    ///
    /// # Errors
    ///
    /// 空输入、非本 locale 的数字字形、错误分组、多个小数点、缺失整数或
    /// 小数部分、超出有限 `f64` 范围返回 [`NumberParseError`]。
    pub fn parse_number(&self, input: &str) -> Result<f64, NumberParseError> {
        number::parse(&self.number_format, input, &data(self.locale).digits)
    }
}

impl Default for LocaleProvider {
    /// 没有配置 locale 时的显式默认：`en-US`。
    fn default() -> Self {
        Self::new(Locale::EnUs)
    }
}
