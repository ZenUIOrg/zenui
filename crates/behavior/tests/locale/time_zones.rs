//! 固定偏移、瞬时时间与夏令时切换的显式行为。

use zenui_behavior::locale::{
    CivilDate, DateError, DateTimeError, Instant, Locale, LocaleProvider, OffsetError, TimeError,
    TimeOfDay, UtcOffset, Weekday, ZonedDateTime,
};

fn date(year: i32, month: u8, day: u8) -> CivilDate {
    CivilDate::from_ymd(year, month, day).expect("valid date")
}

fn time(hour: u8, minute: u8, second: u8) -> TimeOfDay {
    TimeOfDay::new(hour, minute, second).expect("valid time")
}

fn offset(minutes: i16) -> UtcOffset {
    UtcOffset::from_minutes(minutes).expect("valid offset")
}

fn instant(seconds: i64) -> Instant {
    Instant::from_unix_seconds(seconds)
}

#[test]
fn utc_offsets_are_bounded() {
    assert_eq!(
        UtcOffset::from_minutes(-720).map(UtcOffset::minutes),
        Ok(-720)
    );
    assert_eq!(
        UtcOffset::from_minutes(840).map(UtcOffset::minutes),
        Ok(840)
    );
    assert_eq!(
        UtcOffset::from_minutes(-721),
        Err(OffsetError::OutOfRange { minutes: -721 })
    );
    assert_eq!(
        UtcOffset::from_minutes(841),
        Err(OffsetError::OutOfRange { minutes: 841 })
    );
    assert_eq!(UtcOffset::utc().minutes(), 0);
}

#[test]
fn civil_components_validate_their_ranges() {
    assert_eq!(
        CivilDate::from_ymd(2026, 13, 1),
        Err(DateError::MonthOutOfRange { month: 13 })
    );
    assert_eq!(
        CivilDate::from_ymd(2026, 2, 29),
        Err(DateError::DayOutOfRange {
            year: 2026,
            month: 2,
            day: 29,
        })
    );
    assert_eq!(
        CivilDate::from_ymd(0, 1, 1),
        Err(DateError::YearOutOfRange { year: 0 })
    );
    assert_eq!(
        TimeOfDay::new(24, 0, 0),
        Err(TimeError::HourOutOfRange { hour: 24 })
    );
    assert_eq!(
        TimeOfDay::new(0, 60, 0),
        Err(TimeError::MinuteOutOfRange { minute: 60 })
    );
    assert_eq!(
        TimeOfDay::new(0, 0, 60),
        Err(TimeError::SecondOutOfRange { second: 60 })
    );
}

#[test]
fn an_instant_maps_to_utc_civil_components() {
    let epoch = ZonedDateTime::new(instant(0), UtcOffset::utc()).expect("zoned");
    assert_eq!(epoch.date(), date(1970, 1, 1));
    assert_eq!(epoch.time(), time(0, 0, 0));
    assert_eq!(epoch.weekday(), Weekday::Thursday);
    assert_eq!(epoch.instant().unix_seconds(), 0);
    assert_eq!(epoch.offset().minutes(), 0);

    let before = ZonedDateTime::new(instant(-1), UtcOffset::utc()).expect("zoned");
    assert_eq!(before.date(), date(1969, 12, 31));
    assert_eq!(before.time(), time(23, 59, 59));
    assert_eq!(before.weekday(), Weekday::Wednesday);
}

#[test]
fn the_same_instant_formats_differently_under_different_offsets() {
    let provider = LocaleProvider::new(Locale::EnUs);
    // 2026-03-08T03:00:00Z.
    let value = instant(1_772_938_800);
    let east = ZonedDateTime::new(value, offset(840)).expect("zoned");
    let west = ZonedDateTime::new(value, offset(-660)).expect("zoned");
    assert_eq!(east.date(), date(2026, 3, 8));
    assert_eq!(east.time(), time(17, 0, 0));
    assert_eq!(west.date(), date(2026, 3, 7));
    assert_eq!(west.time(), time(16, 0, 0));
    assert_eq!(provider.format_zoned(east), "3/8/2026, 5:00 PM");
    assert_eq!(provider.format_zoned(west), "3/7/2026, 4:00 PM");
}

#[test]
fn spring_forward_skips_a_wall_hour_with_explicit_offsets() {
    let provider = LocaleProvider::new(Locale::EnUs);
    // America/New_York: 2026-03-08T06:59:59Z is 01:59:59 at UTC-5,
    // 2026-03-08T07:00:00Z is 03:00:00 at UTC-4.
    let before = ZonedDateTime::new(instant(1_772_953_199), offset(-300)).expect("zoned");
    let after = ZonedDateTime::new(instant(1_772_953_200), offset(-240)).expect("zoned");
    assert_eq!(before.date(), date(2026, 3, 8));
    assert_eq!(before.time(), time(1, 59, 59));
    assert_eq!(after.date(), date(2026, 3, 8));
    assert_eq!(after.time(), time(3, 0, 0));
    assert_eq!(provider.format_time(before.time()), "1:59 AM");
    assert_eq!(provider.format_time(after.time()), "3:00 AM");
}

#[test]
fn fall_back_repeats_a_wall_hour_with_explicit_offsets() {
    // America/New_York: 2026-11-01T05:59:59Z is 01:59:59 at UTC-4,
    // 2026-11-01T06:00:00Z is 01:00:00 at UTC-5.
    let first = ZonedDateTime::new(instant(1_793_512_799), offset(-240)).expect("zoned");
    let second = ZonedDateTime::new(instant(1_793_512_800), offset(-300)).expect("zoned");
    assert_eq!(first.time(), time(1, 59, 59));
    assert_eq!(second.time(), time(1, 0, 0));
    assert_eq!(second.time().second(), 0);
    assert!(first.instant().unix_seconds() < second.instant().unix_seconds());
}

#[test]
fn wall_time_round_trips_with_a_fixed_offset() {
    let moment = date(2026, 3, 8);
    let clock = time(15, 5, 0);
    let zoned = ZonedDateTime::from_local(moment, clock, offset(-240)).expect("zoned");
    assert_eq!(zoned.date(), moment);
    assert_eq!(zoned.time(), clock);
    assert_eq!(zoned.instant().unix_seconds(), 1_772_996_700);
    let round_trip = ZonedDateTime::new(zoned.instant(), offset(-240)).expect("zoned");
    assert_eq!(round_trip.date(), moment);
    assert_eq!(round_trip.time(), clock);
}

#[test]
fn instants_outside_the_civil_range_are_rejected() {
    assert_eq!(
        ZonedDateTime::new(instant(i64::MAX), UtcOffset::utc()),
        Err(DateTimeError::OutOfRange)
    );
    assert_eq!(
        ZonedDateTime::new(instant(i64::MIN), UtcOffset::utc()),
        Err(DateTimeError::OutOfRange)
    );
    assert_eq!(
        ZonedDateTime::new(instant(i64::MIN), offset(840)),
        Err(DateTimeError::OutOfRange)
    );
    let just_past = date(9999, 12, 31);
    let days = just_past.to_epoch_days() + 1;
    let seconds = days * 86_400;
    assert_eq!(
        ZonedDateTime::new(instant(seconds), UtcOffset::utc()),
        Err(DateTimeError::OutOfRange)
    );
}
