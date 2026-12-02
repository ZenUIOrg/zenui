//! 公历日期、一天中的时间、UTC 偏移与带偏移的瞬时时间。
//!
//! 所有换算都是确定性的 proleptic Gregorian 计算：不读取系统时区，不采样
//! 系统 locale，也不实现夏令时规则。一个 `Instant` 落在哪个墙钟时刻，只由
//! 调用方传入的 [`UtcOffset`] 决定；夏令时切换表现为调用方选择不同偏移的
//! 两个瞬时时间。

use std::fmt;

/// 公历月份，顺序是一月到十二月。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Month {
    /// 一月。
    January,
    /// 二月。
    February,
    /// 三月。
    March,
    /// 四月。
    April,
    /// 五月。
    May,
    /// 六月。
    June,
    /// 七月。
    July,
    /// 八月。
    August,
    /// 九月。
    September,
    /// 十月。
    October,
    /// 十一月。
    November,
    /// 十二月。
    December,
}

impl Month {
    /// 按一月到十二月的顺序排列的全部月份。
    pub const ALL: [Month; 12] = [
        Month::January,
        Month::February,
        Month::March,
        Month::April,
        Month::May,
        Month::June,
        Month::July,
        Month::August,
        Month::September,
        Month::October,
        Month::November,
        Month::December,
    ];

    /// 公历月份编号，一月是 1。
    pub const fn number(self) -> u8 {
        match self {
            Self::January => 1,
            Self::February => 2,
            Self::March => 3,
            Self::April => 4,
            Self::May => 5,
            Self::June => 6,
            Self::July => 7,
            Self::August => 8,
            Self::September => 9,
            Self::October => 10,
            Self::November => 11,
            Self::December => 12,
        }
    }

    /// 由 1–12 的月份编号构造。
    ///
    /// # Errors
    ///
    /// 编号不在 1–12 时返回 [`DateError::MonthOutOfRange`]。
    pub fn from_number(number: u8) -> Result<Self, DateError> {
        match number {
            1 => Ok(Self::January),
            2 => Ok(Self::February),
            3 => Ok(Self::March),
            4 => Ok(Self::April),
            5 => Ok(Self::May),
            6 => Ok(Self::June),
            7 => Ok(Self::July),
            8 => Ok(Self::August),
            9 => Ok(Self::September),
            10 => Ok(Self::October),
            11 => Ok(Self::November),
            12 => Ok(Self::December),
            other => Err(DateError::MonthOutOfRange { month: other }),
        }
    }

    /// 该月在给定年份的天数。
    ///
    /// 年份按 proleptic Gregorian 规则判断闰年，因此 0 与负数年份也有定义；
    /// [`CivilDate`] 只接受 1–9999 年。
    pub const fn days_in(self, year: i32) -> u8 {
        match self {
            Self::January
            | Self::March
            | Self::May
            | Self::July
            | Self::August
            | Self::October
            | Self::December => 31,
            Self::April | Self::June | Self::September | Self::November => 30,
            Self::February => {
                if is_leap_year(year) {
                    29
                } else {
                    28
                }
            }
        }
    }

    /// 下一月；十二月回绕到一月。
    pub const fn next(self) -> Self {
        match self {
            Self::January => Self::February,
            Self::February => Self::March,
            Self::March => Self::April,
            Self::April => Self::May,
            Self::May => Self::June,
            Self::June => Self::July,
            Self::July => Self::August,
            Self::August => Self::September,
            Self::September => Self::October,
            Self::October => Self::November,
            Self::November => Self::December,
            Self::December => Self::January,
        }
    }

    /// 上一月；一月回绕到十二月。
    pub const fn previous(self) -> Self {
        match self {
            Self::January => Self::December,
            Self::February => Self::January,
            Self::March => Self::February,
            Self::April => Self::March,
            Self::May => Self::April,
            Self::June => Self::May,
            Self::July => Self::June,
            Self::August => Self::July,
            Self::September => Self::August,
            Self::October => Self::September,
            Self::November => Self::October,
            Self::December => Self::November,
        }
    }
}

/// 公历闰年判断。
pub const fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// 星期，顺序是周一到周日。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Weekday {
    /// 星期一。
    Monday,
    /// 星期二。
    Tuesday,
    /// 星期三。
    Wednesday,
    /// 星期四。
    Thursday,
    /// 星期五。
    Friday,
    /// 星期六。
    Saturday,
    /// 星期日。
    Sunday,
}

impl Weekday {
    /// 按周一到周日的顺序排列的全部星期。
    pub const ALL: [Weekday; 7] = [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ];

    /// 下一星期；周日回绕到周一。
    pub const fn next(self) -> Self {
        match self {
            Self::Monday => Self::Tuesday,
            Self::Tuesday => Self::Wednesday,
            Self::Wednesday => Self::Thursday,
            Self::Thursday => Self::Friday,
            Self::Friday => Self::Saturday,
            Self::Saturday => Self::Sunday,
            Self::Sunday => Self::Monday,
        }
    }

    /// 上一星期；周一回绕到周日。
    pub const fn previous(self) -> Self {
        match self {
            Self::Monday => Self::Sunday,
            Self::Tuesday => Self::Monday,
            Self::Wednesday => Self::Tuesday,
            Self::Thursday => Self::Wednesday,
            Self::Friday => Self::Thursday,
            Self::Saturday => Self::Friday,
            Self::Sunday => Self::Saturday,
        }
    }

    /// 从 `first` 到 `self` 的天数，取值 0–6。
    ///
    /// 周历按 `first` 开始排列时，用它定位一周中的列。
    pub const fn offset_from(self, first: Weekday) -> u8 {
        (self.sunday_index() + 7 - first.sunday_index()) % 7
    }

    /// 星期一为 0、星期日为 6 的索引，与 locale 表的星期名顺序一致。
    pub(crate) const fn monday_index(self) -> usize {
        match self {
            Self::Monday => 0,
            Self::Tuesday => 1,
            Self::Wednesday => 2,
            Self::Thursday => 3,
            Self::Friday => 4,
            Self::Saturday => 5,
            Self::Sunday => 6,
        }
    }

    /// 星期日为 0、星期六为 6 的索引。
    pub(crate) const fn sunday_index(self) -> u8 {
        match self {
            Self::Monday => 1,
            Self::Tuesday => 2,
            Self::Wednesday => 3,
            Self::Thursday => 4,
            Self::Friday => 5,
            Self::Saturday => 6,
            Self::Sunday => 0,
        }
    }

    pub(crate) const fn from_sunday_index(index: u8) -> Self {
        match index % 7 {
            0 => Self::Sunday,
            1 => Self::Monday,
            2 => Self::Tuesday,
            3 => Self::Wednesday,
            4 => Self::Thursday,
            5 => Self::Friday,
            _ => Self::Saturday,
        }
    }
}

/// 公历日期，年份范围 1–9999。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    year: i32,
    month: Month,
    day: u8,
}

impl CivilDate {
    /// 支持的最小年份。
    pub const MIN_YEAR: i32 = 1;
    /// 支持的最大年份。
    pub const MAX_YEAR: i32 = 9999;

    /// 由年、月、日构造并校验。
    ///
    /// # Errors
    ///
    /// 年份不在 [`Self::MIN_YEAR`]–[`Self::MAX_YEAR`] 时返回
    /// [`DateError::YearOutOfRange`]；日不在该月天数范围内（含 0）时返回
    /// [`DateError::DayOutOfRange`]。
    pub fn new(year: i32, month: Month, day: u8) -> Result<Self, DateError> {
        if !(Self::MIN_YEAR..=Self::MAX_YEAR).contains(&year) {
            return Err(DateError::YearOutOfRange { year });
        }
        if day == 0 || day > month.days_in(year) {
            return Err(DateError::DayOutOfRange {
                year,
                month: month.number(),
                day,
            });
        }
        Ok(Self { year, month, day })
    }

    /// 由数值月份构造并校验。
    ///
    /// # Errors
    ///
    /// 月份不在 1–12 时返回 [`DateError::MonthOutOfRange`]；其余校验同
    /// [`Self::new`]。
    pub fn from_ymd(year: i32, month: u8, day: u8) -> Result<Self, DateError> {
        Self::new(year, Month::from_number(month)?, day)
    }

    /// 年份。
    pub const fn year(self) -> i32 {
        self.year
    }

    /// 月份。
    pub const fn month(self) -> Month {
        self.month
    }

    /// 日。
    pub const fn day(self) -> u8 {
        self.day
    }

    /// 该日期是星期几。
    pub const fn weekday(self) -> Weekday {
        Weekday::from_sunday_index(((self.to_epoch_days() + 4).rem_euclid(7)) as u8)
    }

    /// 距 1970-01-01 的天数，之前为负。
    pub const fn to_epoch_days(self) -> i64 {
        days_from_civil(self.year, self.month.number() as u32, self.day as u32)
    }

    /// 由距 1970-01-01 的天数还原日期。
    ///
    /// # Errors
    ///
    /// 结果年份不在 1–9999 时返回 [`DateError::EpochOutOfRange`]。
    pub fn from_epoch_days(days: i64) -> Result<Self, DateError> {
        // 换算只支持年份范围内的天数；极端 i64 值会先被拒绝，避免它在
        // proleptic Gregorian 运算里溢出。
        if !(MIN_EPOCH_DAY..=MAX_EPOCH_DAY).contains(&days) {
            return Err(DateError::EpochOutOfRange { days });
        }
        let (year, month, day) = civil_from_days(days);
        let month =
            Month::from_number(month as u8).map_err(|_| DateError::EpochOutOfRange { days })?;
        Self::new(year as i32, month, day as u8).map_err(|_| DateError::EpochOutOfRange { days })
    }

    /// 加减天数；结果超出 1–9999 年时返回 `None`。
    ///
    /// 天数是任意整数，跨越月、年与闰日都按公历连续计算。
    pub fn checked_add_days(self, days: i64) -> Option<Self> {
        Self::from_epoch_days(self.to_epoch_days().checked_add(days)?).ok()
    }
}

/// 支持年份对应的 epoch 天数范围。
///
/// `civil_from_days` 只在范围内调用：范围外的 i64 天数在换算中会溢出。
const MIN_EPOCH_DAY: i64 = days_from_civil(CivilDate::MIN_YEAR, 1, 1);
const MAX_EPOCH_DAY: i64 = days_from_civil(CivilDate::MAX_YEAR, 12, 31);

/// 一天中的时间，精确到秒。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay {
    hour: u8,
    minute: u8,
    second: u8,
}

impl TimeOfDay {
    /// 由时、分、秒构造并校验。
    ///
    /// # Errors
    ///
    /// 时不在 0–23、分或秒不在 0–59 时返回对应的 [`TimeError`] 变体。
    pub fn new(hour: u8, minute: u8, second: u8) -> Result<Self, TimeError> {
        if hour > 23 {
            return Err(TimeError::HourOutOfRange { hour });
        }
        if minute > 59 {
            return Err(TimeError::MinuteOutOfRange { minute });
        }
        if second > 59 {
            return Err(TimeError::SecondOutOfRange { second });
        }
        Ok(Self {
            hour,
            minute,
            second,
        })
    }

    /// 时（0–23）。
    pub const fn hour(self) -> u8 {
        self.hour
    }

    /// 分（0–59）。
    pub const fn minute(self) -> u8 {
        self.minute
    }

    /// 秒（0–59）。
    pub const fn second(self) -> u8 {
        self.second
    }

    /// 从午夜起的秒数，范围 0–86399。
    pub const fn seconds_since_midnight(self) -> u32 {
        self.hour as u32 * 3_600 + self.minute as u32 * 60 + self.second as u32
    }

    /// 调用方保证 `seconds` 小于 86_400。
    pub(crate) const fn from_seconds_since_midnight(seconds: u32) -> Self {
        Self {
            hour: (seconds / 3_600) as u8,
            minute: ((seconds % 3_600) / 60) as u8,
            second: (seconds % 60) as u8,
        }
    }
}

/// 相对 UTC 的固定偏移，精度到分钟。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UtcOffset {
    minutes: i16,
}

impl UtcOffset {
    /// 允许的最西偏移：UTC-12:00。
    pub const MIN_MINUTES: i16 = -12 * 60;
    /// 允许的最东偏移：UTC+14:00。
    pub const MAX_MINUTES: i16 = 14 * 60;

    /// 由分钟数构造。
    ///
    /// # Errors
    ///
    /// 分钟数不在 [`Self::MIN_MINUTES`]–[`Self::MAX_MINUTES`] 时返回
    /// [`OffsetError::OutOfRange`]。
    pub fn from_minutes(minutes: i16) -> Result<Self, OffsetError> {
        if !(Self::MIN_MINUTES..=Self::MAX_MINUTES).contains(&minutes) {
            return Err(OffsetError::OutOfRange { minutes });
        }
        Ok(Self { minutes })
    }

    /// UTC 偏移。
    pub const fn utc() -> Self {
        Self { minutes: 0 }
    }

    /// 偏移分钟数，东为正、西为负。
    pub const fn minutes(self) -> i16 {
        self.minutes
    }
}

/// 自 Unix epoch（1970-01-01T00:00:00Z）起的 UTC 秒数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant {
    seconds: i64,
}

impl Instant {
    /// 由 Unix 秒数构造；1970 年之前为负。
    pub const fn from_unix_seconds(seconds: i64) -> Self {
        Self { seconds }
    }

    /// Unix 秒数。
    pub const fn unix_seconds(self) -> i64 {
        self.seconds
    }
}

/// 一个瞬时时间与一个固定 UTC 偏移的组合。
///
/// 构造时把两者换算成墙钟日期与时间并校验范围；之后读取 [`Self::date`]、
/// [`Self::time`] 与 [`Self::weekday`] 不再失败。偏移不是时区：调用方在
/// 夏令时切换的两侧分别传入切换前后的偏移，本类型不做任何推断。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ZonedDateTime {
    instant: Instant,
    offset: UtcOffset,
    date: CivilDate,
    time: TimeOfDay,
}

impl ZonedDateTime {
    /// 由瞬时时间与偏移构造。
    ///
    /// # Errors
    ///
    /// 换算出的墙钟日期超出 1–9999 年，或秒数与偏移相加溢出时返回
    /// [`DateTimeError::OutOfRange`]。
    pub fn new(instant: Instant, offset: UtcOffset) -> Result<Self, DateTimeError> {
        let local = local_seconds(instant, offset).ok_or(DateTimeError::OutOfRange)?;
        let days = local.div_euclid(86_400);
        if !(MIN_EPOCH_DAY..=MAX_EPOCH_DAY).contains(&days) {
            return Err(DateTimeError::OutOfRange);
        }
        let (year, month, day) = civil_from_days(days);
        // 日期分量由公历算法给出，月份必然在 1–12；直接按索引取枚举。
        let date = CivilDate {
            year: year as i32,
            month: Month::ALL[(month - 1) as usize],
            day: day as u8,
        };
        let time = TimeOfDay::from_seconds_since_midnight(local.rem_euclid(86_400) as u32);
        Ok(Self {
            instant,
            offset,
            date,
            time,
        })
    }

    /// 由墙钟日期、时间与固定偏移构造。
    ///
    /// 同一墙钟时间在夏令时回拨的重复小时内对应两个瞬时时间；固定偏移无法
    /// 区分它们，调用方必须先决定采用切换前还是切换后的偏移。
    ///
    /// # Errors
    ///
    /// 换算出的秒数溢出，或墙钟日期超出 1–9999 年时返回
    /// [`DateTimeError::OutOfRange`]。
    pub fn from_local(
        date: CivilDate,
        time: TimeOfDay,
        offset: UtcOffset,
    ) -> Result<Self, DateTimeError> {
        let seconds = date
            .to_epoch_days()
            .checked_mul(86_400)
            .and_then(|seconds| seconds.checked_add(i64::from(time.seconds_since_midnight())))
            .and_then(|seconds| seconds.checked_sub(i64::from(offset.minutes()) * 60))
            .ok_or(DateTimeError::OutOfRange)?;
        Self::new(Instant::from_unix_seconds(seconds), offset)
    }

    /// 瞬时时间。
    pub const fn instant(self) -> Instant {
        self.instant
    }

    /// 固定偏移。
    pub const fn offset(self) -> UtcOffset {
        self.offset
    }

    /// 偏移下的墙钟日期。
    pub const fn date(self) -> CivilDate {
        self.date
    }

    /// 偏移下的墙钟时间。
    pub const fn time(self) -> TimeOfDay {
        self.time
    }

    /// 偏移下的墙钟星期。
    pub const fn weekday(self) -> Weekday {
        self.date.weekday()
    }
}

/// `instant` 加上偏移后的本地秒数；溢出返回 `None`。
fn local_seconds(instant: Instant, offset: UtcOffset) -> Option<i64> {
    instant
        .unix_seconds()
        .checked_add(i64::from(offset.minutes()) * 60)
}

/// 公历日期 → 距 1970-01-01 的天数。
///
/// Howard Hinnant 的 `days_from_civil`：把三月当作年首，使闰日落在年末，
/// 从而不用分支处理二月。
const fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = year as i64;
    let month = month as i64;
    let day = day as i64;
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// 距 1970-01-01 的天数 → 公历日期；`days_from_civil` 的逆运算。
///
/// 年份保持 i64：极端天数换算出的年份超出 i32，调用方必须先按支持范围
/// 核定再收窄。
const fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = year + if month <= 2 { 1 } else { 0 };
    (year, month as u32, day as u32)
}

/// 日期构造失败。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateError {
    /// 年份不在 1–9999。
    YearOutOfRange {
        /// 调用方给出的年份。
        year: i32,
    },
    /// 月份编号不在 1–12。
    MonthOutOfRange {
        /// 调用方给出的月份编号。
        month: u8,
    },
    /// 日不在该月天数范围内，或为 0。
    DayOutOfRange {
        /// 年份。
        year: i32,
        /// 月份编号。
        month: u8,
        /// 调用方给出的日。
        day: u8,
    },
    /// 由 epoch 天数还原时超出支持年份。
    EpochOutOfRange {
        /// 调用方给出的 epoch 天数。
        days: i64,
    },
}

impl fmt::Display for DateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::YearOutOfRange { year } => write!(
                formatter,
                "year {year} is outside the supported range {}-{}",
                CivilDate::MIN_YEAR,
                CivilDate::MAX_YEAR
            ),
            Self::MonthOutOfRange { month } => {
                write!(formatter, "month {month} is outside 1-12")
            }
            Self::DayOutOfRange { year, month, day } => write!(
                formatter,
                "day {day} is outside the days of {year}-{month:02}"
            ),
            Self::EpochOutOfRange { days } => {
                write!(
                    formatter,
                    "epoch day {days} is outside the supported year range"
                )
            }
        }
    }
}

impl std::error::Error for DateError {}

/// 时间构造失败。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeError {
    /// 时不在 0–23。
    HourOutOfRange {
        /// 调用方给出的时。
        hour: u8,
    },
    /// 分不在 0–59。
    MinuteOutOfRange {
        /// 调用方给出的分。
        minute: u8,
    },
    /// 秒不在 0–59。
    SecondOutOfRange {
        /// 调用方给出的秒。
        second: u8,
    },
}

impl fmt::Display for TimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HourOutOfRange { hour } => write!(formatter, "hour {hour} is outside 0-23"),
            Self::MinuteOutOfRange { minute } => {
                write!(formatter, "minute {minute} is outside 0-59")
            }
            Self::SecondOutOfRange { second } => {
                write!(formatter, "second {second} is outside 0-59")
            }
        }
    }
}

impl std::error::Error for TimeError {}

/// UTC 偏移构造失败。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OffsetError {
    /// 分钟数不在 UTC-12:00–UTC+14:00。
    OutOfRange {
        /// 调用方给出的分钟数。
        minutes: i16,
    },
}

impl fmt::Display for OffsetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange { minutes } => write!(
                formatter,
                "UTC offset {minutes} minutes is outside {}-{}",
                UtcOffset::MIN_MINUTES,
                UtcOffset::MAX_MINUTES
            ),
        }
    }
}

impl std::error::Error for OffsetError {}

/// 带偏移时刻构造失败。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateTimeError {
    /// 墙钟日期超出 1–9999 年，或秒数换算溢出。
    OutOfRange,
}

impl fmt::Display for DateTimeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("zoned date-time is outside the supported year range")
    }
}

impl std::error::Error for DateTimeError {}
