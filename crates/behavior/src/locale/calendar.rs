//! 日历网格的纯日期模型：年月、六周网格与 ISO 周编号。
//!
//! 这一层只做 proleptic Gregorian 的整数运算：不读系统时钟、不采样 locale、
//! 不依赖时区数据库。可见月份、周起始与今天标记都由调用方显式传入，因此
//! 同一组输入在任何机器上得到同一份 42 格网格；[`MonthGrid`] 的格子在支持
//! 年份边界之外是 `None`，调用方据此渲染空位而不是伪造日期。
//!
//! [`YearMonth`] 与 [`CivilDate`] 一样只接受 1–9999 年。网格是固定的 6 行
//! × 7 列：首格是可见月第一天的所在周起点，末格是首格之后第 41 天；相邻月
//! 的日期也在网格中，调用方可以据此让键盘导航连续跨月。

use super::civil::{CivilDate, DateError, Month, Weekday};

/// 一个公历年月。
///
/// 年份范围与 [`CivilDate`] 一致（1–9999）。月份是 [`Month`]，不把“某日”
/// 混进月份身份；需要具体日期时用 [`Self::first_day`]、[`Self::last_day`]
/// 或 [`Self::with_day_clamped`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct YearMonth {
    year: i32,
    month: Month,
}

impl YearMonth {
    /// 支持的最小年份。
    pub const MIN_YEAR: i32 = CivilDate::MIN_YEAR;
    /// 支持的最大年份。
    pub const MAX_YEAR: i32 = CivilDate::MAX_YEAR;

    /// 由年与月构造。
    ///
    /// # Errors
    ///
    /// 年份不在 1–9999 时返回 [`DateError::YearOutOfRange`]。
    pub fn new(year: i32, month: Month) -> Result<Self, DateError> {
        if !(Self::MIN_YEAR..=Self::MAX_YEAR).contains(&year) {
            return Err(DateError::YearOutOfRange { year });
        }
        Ok(Self { year, month })
    }

    /// 由数值月份构造。
    ///
    /// # Errors
    ///
    /// 年份越界或月份不在 1–12 时返回对应的 [`DateError`]。
    pub fn from_ym(year: i32, month: u8) -> Result<Self, DateError> {
        Self::new(year, Month::from_number(month)?)
    }

    /// 日期所在的年月。
    pub const fn from_date(date: CivilDate) -> Self {
        Self {
            year: date.year(),
            month: date.month(),
        }
    }

    /// 年份。
    pub const fn year(self) -> i32 {
        self.year
    }

    /// 月份。
    pub const fn month(self) -> Month {
        self.month
    }

    /// 本月第一天。
    pub fn first_day(self) -> CivilDate {
        CivilDate::new(self.year, self.month, 1)
            .expect("a supported year and month have a first day")
    }

    /// 本月最后一天。
    pub fn last_day(self) -> CivilDate {
        CivilDate::new(self.year, self.month, self.days())
            .expect("a supported year and month have a last day")
    }

    /// 本月天数（28–31）。
    pub const fn days(self) -> u8 {
        self.month.days_in(self.year)
    }

    /// 日期是否落在本月。
    pub const fn contains(self, date: CivilDate) -> bool {
        date.year() == self.year && date.month().number() == self.month.number()
    }

    /// 下一个月；9999 年十二月没有下一个月。
    pub fn next(self) -> Option<Self> {
        if self.month == Month::December {
            if self.year == Self::MAX_YEAR {
                return None;
            }
            return Self::new(self.year + 1, Month::January).ok();
        }
        Self::new(self.year, self.month.next()).ok()
    }

    /// 上一个月；1 年一月没有上一个月。
    pub fn previous(self) -> Option<Self> {
        if self.month == Month::January {
            if self.year == Self::MIN_YEAR {
                return None;
            }
            return Self::new(self.year - 1, Month::December).ok();
        }
        Self::new(self.year, self.month.previous()).ok()
    }

    /// 加减月份；结果超出支持年份时返回 `None`。
    ///
    /// `months` 是任意整数，正负都按公历月序连续计算。
    pub fn checked_add_months(self, months: i64) -> Option<Self> {
        let index = i64::from(self.year)
            .checked_mul(12)?
            .checked_add(i64::from(self.month.number()) - 1)?
            .checked_add(months)?;
        let year = index.div_euclid(12);
        let month = Month::from_number((index.rem_euclid(12) + 1) as u8).ok()?;
        let year = i32::try_from(year).ok()?;
        Self::new(year, month).ok()
    }

    /// 本月内取 `day`，超出天数时夹到本月最后一天；`day == 0` 按 1 处理。
    ///
    /// 键盘翻月时用它保留“同一个日”，2 月 29 日在平年落到 2 月 28 日。
    pub fn with_day_clamped(self, day: u8) -> CivilDate {
        let day = day.clamp(1, self.days());
        CivilDate::new(self.year, self.month, day).expect("day is clamped into the month")
    }

    /// 月序键：`year * 12 + month - 1`，用于比较与夹取。
    pub const fn index_key(self) -> i64 {
        self.year as i64 * 12 + (self.month.number() as i64 - 1)
    }
}

/// 六周 × 七列的月历网格。
///
/// 格子按可见月第一天的所在周起点排列，始终 42 个：相邻月的日期也在网格
/// 中，边界年份之外的位置是 `None`。网格是值类型，`new` 每次都重新计算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonthGrid {
    month: YearMonth,
    week_start: Weekday,
    cells: [Option<CivilDate>; Self::CELLS],
}

impl MonthGrid {
    /// 固定行数。
    pub const ROWS: usize = 6;
    /// 固定列数。
    pub const COLUMNS: usize = 7;
    /// 固定格子数。
    pub const CELLS: usize = Self::ROWS * Self::COLUMNS;

    /// 构造网格；`week_start` 决定第一列是星期几。
    pub fn new(month: YearMonth, week_start: Weekday) -> Self {
        let first = month.first_day();
        // `offset_from` 取值 0–6：首日所在周还是从 `week_start` 起算的同一周。
        let lead = i64::from(first.weekday().offset_from(week_start));
        let start = first.to_epoch_days() - lead;
        let mut cells = [None; Self::CELLS];
        for (index, cell) in cells.iter_mut().enumerate() {
            *cell = CivilDate::from_epoch_days(start + index as i64).ok();
        }
        Self {
            month,
            week_start,
            cells,
        }
    }

    /// 可见月份。
    pub const fn month(self) -> YearMonth {
        self.month
    }

    /// 第一列的星期。
    pub const fn week_start(self) -> Weekday {
        self.week_start
    }

    /// 按行列取格子；越界返回 `None`，边界年份之外也是 `None`。
    pub fn cell(self, row: usize, column: usize) -> Option<CivilDate> {
        if row >= Self::ROWS || column >= Self::COLUMNS {
            return None;
        }
        self.cells[row * Self::COLUMNS + column]
    }

    /// 全部格子，行优先。
    pub const fn cells(self) -> [Option<CivilDate>; Self::CELLS] {
        self.cells
    }

    /// 日期在网格中的线性下标；不在网格中返回 `None`。
    pub fn index_of(self, date: CivilDate) -> Option<usize> {
        self.cells.iter().position(|cell| *cell == Some(date))
    }

    /// 线性下标对应的行列；越界返回 `None`。
    pub fn position(index: usize) -> Option<(usize, usize)> {
        (index < Self::CELLS).then_some((index / Self::COLUMNS, index % Self::COLUMNS))
    }
}

/// 一段闭区间日期范围，始终满足 `start <= end`。
///
/// 构造与夹取是纯日期运算：不读时钟、不采 locale、不依赖时区。端点按公历
/// 日序比较；反向输入在构造时交换端点，因此任何来源（受控值、文本输入、
/// 指针手势）经过类型边界后都只有一种顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DateRange {
    start: CivilDate,
    end: CivilDate,
}

impl DateRange {
    /// 由两个端点构造；端点反向时自动交换。
    pub fn new(first: CivilDate, second: CivilDate) -> Self {
        if first <= second {
            Self {
                start: first,
                end: second,
            }
        } else {
            Self {
                start: second,
                end: first,
            }
        }
    }

    /// 单日范围。
    pub const fn single(date: CivilDate) -> Self {
        Self {
            start: date,
            end: date,
        }
    }

    /// 较早端点。
    pub const fn start(self) -> CivilDate {
        self.start
    }

    /// 较晚端点。
    pub const fn end(self) -> CivilDate {
        self.end
    }

    /// 端点相同。
    pub const fn is_single_day(self) -> bool {
        self.start.day() == self.end.day()
            && self.start.month().number() == self.end.month().number()
            && self.start.year() == self.end.year()
    }

    /// 日期是否落在闭区间内。
    pub const fn contains(self, date: CivilDate) -> bool {
        let day = date.to_epoch_days();
        day >= self.start.to_epoch_days() && day <= self.end.to_epoch_days()
    }

    /// 两端包含的日历天数；单日范围是 1。
    pub fn days(self) -> u32 {
        let span = self.end.to_epoch_days() - self.start.to_epoch_days();
        u32::try_from(span + 1).unwrap_or(u32::MAX)
    }

    /// 与 `[min, max]` 的交集；完全落在边界外时返回 `None`。
    ///
    /// `min`/`max` 为空表示该侧不设界。空交集不是错误：调用方据此隐藏
    /// 选中高亮，而不是伪造一个空范围。
    pub fn clamped_to(self, min: Option<CivilDate>, max: Option<CivilDate>) -> Option<Self> {
        let start = min.map_or(self.start, |min| self.start.max(min));
        let end = max.map_or(self.end, |max| self.end.min(max));
        (start <= end).then_some(Self { start, end })
    }
}

/// ISO 8601 周编号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IsoWeek {
    year: i32,
    week: u8,
}

impl IsoWeek {
    /// 周所属的 ISO 周年（可能不同于日期的公历年）。
    pub const fn year(self) -> i32 {
        self.year
    }

    /// 一年中的周序号，1–53。
    pub const fn week(self) -> u8 {
        self.week
    }
}

/// 按 ISO 8601 计算日期的周编号。
///
/// 一周从星期一开始，包含星期四的那一周属于该周所在的年。支持范围内的
/// 日期总能在 1–9999 年内找到 ISO 周年；只有周年落到支持范围之外（理论上
/// 只可能出现在绝对边界）才返回 `None`。
pub fn iso_week(date: CivilDate) -> Option<IsoWeek> {
    let monday_offset = i64::from(date.weekday().offset_from(Weekday::Monday));
    let thursday = date.to_epoch_days() + (3 - monday_offset);
    let january_first = |year: i32| {
        CivilDate::new(year, Month::January, 1)
            .ok()
            .map(CivilDate::to_epoch_days)
    };
    let mut year = date.year();
    if let Some(next) = january_first(year + 1)
        && thursday >= next
    {
        year += 1;
    }
    if let Some(current) = january_first(year)
        && thursday < current
    {
        year -= 1;
    }
    // 第一周是包含 1 月 4 日的那一周；它的星期四才是周编号的锚点。
    let january_fourth = CivilDate::new(year, Month::January, 4).ok()?;
    let anchor_offset = i64::from(january_fourth.weekday().offset_from(Weekday::Monday));
    let anchor = january_fourth.to_epoch_days() + (3 - anchor_offset);
    let week = (thursday - anchor).div_euclid(7) + 1;
    let week = u8::try_from(week).ok()?;
    if !(1..=53).contains(&week) {
        return None;
    }
    Some(IsoWeek { year, week })
}

#[cfg(test)]
mod tests {
    use super::{DateRange, IsoWeek, MonthGrid, YearMonth, iso_week};
    use crate::locale::civil::{CivilDate, Month, Weekday};

    fn date(year: i32, month: u8, day: u8) -> CivilDate {
        CivilDate::from_ymd(year, month, day).expect("test date")
    }

    fn month(year: i32, month: u8) -> YearMonth {
        YearMonth::from_ym(year, month).expect("test month")
    }

    #[test]
    fn leap_years_and_month_lengths_cover_century_rules() {
        assert!(!crate::locale::is_leap_year(1900));
        assert!(crate::locale::is_leap_year(2000));
        assert!(crate::locale::is_leap_year(2024));
        assert!(!crate::locale::is_leap_year(2023));
        assert_eq!(month(1900, 2).days(), 28);
        assert_eq!(month(2000, 2).days(), 29);
        assert_eq!(month(2024, 2).days(), 29);
        assert_eq!(month(2026, 2).days(), 28);
        for (number, days) in [(1, 31), (4, 30), (6, 30), (9, 30), (11, 30), (12, 31)] {
            assert_eq!(month(2026, number).days(), days, "month {number}");
        }
    }

    #[test]
    fn month_navigation_wraps_and_stops_at_the_supported_bounds() {
        assert_eq!(month(2026, 12).next(), Some(month(2027, 1)));
        assert_eq!(month(2026, 1).previous(), Some(month(2025, 12)));
        assert_eq!(month(2026, 3).checked_add_months(-3), Some(month(2025, 12)));
        assert_eq!(month(2026, 3).checked_add_months(13), Some(month(2027, 4)));
        assert_eq!(month(9999, 12).next(), None);
        assert_eq!(month(1, 1).previous(), None);
        assert_eq!(month(1, 1).checked_add_months(-1), None);
        assert_eq!(month(9999, 12).checked_add_months(1), None);
        assert_eq!(month(1, 12).checked_add_months(-11), Some(month(1, 1)));
    }

    #[test]
    fn same_day_clamping_handles_leap_day_and_month_ends() {
        assert_eq!(month(2024, 2).with_day_clamped(29), date(2024, 2, 29));
        assert_eq!(month(2025, 2).with_day_clamped(29), date(2025, 2, 28));
        assert_eq!(month(2026, 4).with_day_clamped(31), date(2026, 4, 30));
        assert_eq!(month(2026, 4).with_day_clamped(0), date(2026, 4, 1));
        assert_eq!(month(2026, 4).with_day_clamped(255), date(2026, 4, 30));
    }

    #[test]
    fn a_sunday_started_month_grid_begins_on_the_first_of_the_month() {
        // 2026-03-01 是星期日。
        let grid = MonthGrid::new(month(2026, 3), Weekday::Sunday);
        assert_eq!(grid.cell(0, 0), Some(date(2026, 3, 1)));
        assert_eq!(grid.cell(0, 6), Some(date(2026, 3, 7)));
        assert_eq!(grid.cell(1, 0), Some(date(2026, 3, 8)));
        assert_eq!(grid.cell(5, 6), Some(date(2026, 4, 11)));
        assert_eq!(grid.month(), month(2026, 3));
        assert_eq!(grid.index_of(date(2026, 3, 14)), Some(13));
        assert_eq!(grid.index_of(date(2026, 5, 1)), None);
        assert_eq!(MonthGrid::position(13), Some((1, 6)));
        assert_eq!(MonthGrid::position(42), None);
    }

    #[test]
    fn leading_and_trailing_days_follow_the_week_start() {
        let sunday = MonthGrid::new(month(2026, 3), Weekday::Sunday);
        let monday = MonthGrid::new(month(2026, 3), Weekday::Monday);
        assert_eq!(sunday.cell(0, 0), Some(date(2026, 3, 1)));
        assert_eq!(monday.cell(0, 0), Some(date(2026, 2, 23)));
        assert_eq!(monday.cell(0, 6), Some(date(2026, 3, 1)));
        assert_eq!(monday.cell(5, 6), Some(date(2026, 4, 5)));
    }

    #[test]
    fn a_four_week_month_leaves_a_full_fortnight_of_trailing_days() {
        // 2026-02-01 是星期日，二月有 28 天：网格后两周全是三月。
        let grid = MonthGrid::new(month(2026, 2), Weekday::Sunday);
        assert_eq!(grid.cell(3, 6), Some(date(2026, 2, 28)));
        assert_eq!(grid.cell(4, 0), Some(date(2026, 3, 1)));
        assert_eq!(grid.cell(5, 6), Some(date(2026, 3, 14)));
    }

    #[test]
    fn cells_are_contiguous_dates() {
        for week_start in Weekday::ALL {
            let grid = MonthGrid::new(month(2026, 3), week_start);
            let cells = grid.cells();
            for pair in cells.windows(2) {
                let (Some(previous), Some(next)) = (pair[0], pair[1]) else {
                    continue;
                };
                assert_eq!(
                    previous.checked_add_days(1),
                    Some(next),
                    "cells stay contiguous for {week_start:?}"
                );
            }
        }
    }

    #[test]
    fn the_supported_year_boundaries_render_empty_cells() {
        // 1 年 1 月 1 日是星期一：星期日为第一列时，前一格超出支持范围。
        let first = MonthGrid::new(month(1, 1), Weekday::Sunday);
        assert_eq!(first.cell(0, 0), None);
        assert_eq!(first.cell(0, 1), Some(date(1, 1, 1)));
        let first_monday = MonthGrid::new(month(1, 1), Weekday::Monday);
        assert_eq!(first_monday.cell(0, 0), Some(date(1, 1, 1)));

        // 9999 年 12 月之后没有日期，尾部若干格为空。
        let last = MonthGrid::new(month(9999, 12), Weekday::Sunday);
        assert!(last.cells().iter().any(Option::is_none));
        assert_eq!(last.cell(5, 6), None);
        assert!(
            last.cells()
                .iter()
                .flatten()
                .all(|cell| cell.year() == 9999)
        );
    }

    #[test]
    fn iso_weeks_follow_the_thursday_rule() {
        let week = |year, month, day| iso_week(date(year, month, day));
        assert_eq!(
            week(2024, 1, 1),
            Some(IsoWeek {
                year: 2024,
                week: 1
            })
        );
        assert_eq!(
            week(2023, 1, 1),
            Some(IsoWeek {
                year: 2022,
                week: 52
            })
        );
        assert_eq!(
            week(2020, 12, 31),
            Some(IsoWeek {
                year: 2020,
                week: 53
            })
        );
        assert_eq!(
            week(2021, 1, 4),
            Some(IsoWeek {
                year: 2021,
                week: 1
            })
        );
        assert_eq!(
            week(2026, 3, 14),
            Some(IsoWeek {
                year: 2026,
                week: 11
            })
        );
        assert_eq!(
            week(2024, 12, 31),
            Some(IsoWeek {
                year: 2025,
                week: 1
            })
        );
        assert_eq!(
            week(9999, 12, 31),
            Some(IsoWeek {
                year: 9999,
                week: 52
            })
        );
        assert_eq!(week(1, 1, 1), Some(IsoWeek { year: 1, week: 1 }));
    }

    #[test]
    fn year_month_contains_only_its_own_month() {
        let value = month(2026, 3);
        assert!(value.contains(date(2026, 3, 1)));
        assert!(value.contains(date(2026, 3, 31)));
        assert!(!value.contains(date(2026, 2, 28)));
        assert!(!value.contains(date(2026, 4, 1)));
        assert_eq!(value.first_day(), date(2026, 3, 1));
        assert_eq!(value.last_day(), date(2026, 3, 31));
        assert_eq!(value.with_day_clamped(15), date(2026, 3, 15));
        assert_eq!(value.index_key(), 2026 * 12 + 2);
        assert!(YearMonth::new(0, Month::January).is_err());
        assert!(YearMonth::new(10_000, Month::January).is_err());
        assert!(YearMonth::from_ym(2026, 13).is_err());
    }

    #[test]
    fn date_ranges_are_ordered_at_construction() {
        let forward = DateRange::new(date(2026, 3, 1), date(2026, 3, 31));
        let backward = DateRange::new(date(2026, 3, 31), date(2026, 3, 1));
        assert_eq!(forward, backward);
        assert_eq!(forward.start(), date(2026, 3, 1));
        assert_eq!(forward.end(), date(2026, 3, 31));
        assert_eq!(forward.days(), 31);
        assert!(!forward.is_single_day());

        let single = DateRange::new(date(2026, 3, 14), date(2026, 3, 14));
        assert!(single.is_single_day());
        assert_eq!(single.days(), 1);
        assert_eq!(DateRange::single(date(2026, 3, 14)), single);
    }

    #[test]
    fn date_ranges_contain_both_endpoints_only() {
        let range = DateRange::new(date(2026, 3, 10), date(2026, 3, 20));
        assert!(range.contains(date(2026, 3, 10)));
        assert!(range.contains(date(2026, 3, 15)));
        assert!(range.contains(date(2026, 3, 20)));
        assert!(!range.contains(date(2026, 3, 9)));
        assert!(!range.contains(date(2026, 3, 21)));
        assert!(!range.contains(date(2026, 2, 28)));
    }

    #[test]
    fn date_ranges_clamp_to_open_and_closed_bounds() {
        let range = DateRange::new(date(2026, 3, 10), date(2026, 3, 20));
        assert_eq!(
            range.clamped_to(Some(date(2026, 3, 15)), None),
            Some(DateRange::new(date(2026, 3, 15), date(2026, 3, 20)))
        );
        assert_eq!(
            range.clamped_to(None, Some(date(2026, 3, 12))),
            Some(DateRange::new(date(2026, 3, 10), date(2026, 3, 12)))
        );
        assert_eq!(
            range.clamped_to(Some(date(2026, 3, 1)), Some(date(2026, 3, 31))),
            Some(range),
            "a range inside the bounds is unchanged"
        );
        assert_eq!(
            range.clamped_to(Some(date(2026, 4, 1)), None),
            None,
            "a range wholly after the lower bound has no intersection"
        );
        assert_eq!(
            range.clamped_to(None, Some(date(2026, 3, 1))),
            None,
            "a range wholly before the upper bound has no intersection"
        );
        assert_eq!(
            range.clamped_to(None, None),
            Some(range),
            "no bounds preserve the range"
        );
    }
}
