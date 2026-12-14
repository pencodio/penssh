//! Calendar dates for modification times, without a date library.
//!
//! The fixtures of the design screens are shown in UTC, so they match the mockups on any machine;
//! real listings are shown in the local time of Windows.

use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Time::{
    SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime,
};

/// Seconds in one day.
const SECONDS_PER_DAY: i64 = 86_400;

/// Turns a calendar date and time (UTC) into seconds since 1970-01-01.
///
/// @param year the year, for example 2026.
/// @param month the month, 1 to 12.
/// @param day the day of the month, 1 to 31.
/// @param hour the hour, 0 to 23.
/// @param minute the minute, 0 to 59.
/// @param second the second, 0 to 59.
/// @return seconds since 1970-01-01 00:00 UTC.
pub fn unix_time(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    days_from_civil(year, month, day) * SECONDS_PER_DAY + hour * 3600 + minute * 60 + second
}

/// Formats a time the way the file lists show it: `2026-11-24 18:15`.
///
/// @param unix seconds since 1970-01-01 UTC.
/// @return the formatted date and time.
pub fn format_minutes(unix: i64) -> String {
    let days = unix.div_euclid(SECONDS_PER_DAY);
    let seconds_of_day = unix.rem_euclid(SECONDS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3600;
    let minute = seconds_of_day % 3600 / 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// Counts the days from 1970-01-01 to a date (Howard Hinnant's `days_from_civil`).
///
/// @param year the year.
/// @param month the month, 1 to 12.
/// @param day the day, 1 to 31.
/// @return days since 1970-01-01, negative before it.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Turns days since 1970-01-01 back into a date (Howard Hinnant's `civil_from_days`).
///
/// @param days days since 1970-01-01.
/// @return the year, month (1 to 12) and day (1 to 31).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Formats a time the way the file lists show real files: `2026-11-24 18:15` in the local time
/// zone of Windows (with the daylight saving rule of that date).
///
/// @param unix seconds since 1970-01-01 UTC.
/// @return the formatted local date and time; UTC when Windows cannot convert it.
pub fn format_local_minutes(unix: i64) -> String {
    let Some(local) = local_system_time(unix) else {
        return format_minutes(unix);
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
    )
}

/// Formats the local time of day of a moment: `12:31:05`, for a process's start time and the
/// Program access log.
///
/// @param unix seconds since 1970-01-01 UTC.
/// @return the local time; UTC when Windows cannot convert it.
pub fn format_local_clock(unix: i64) -> String {
    match local_system_time(unix) {
        Some(local) => format!(
            "{:02}:{:02}:{:02}",
            local.wHour, local.wMinute, local.wSecond
        ),
        None => {
            let seconds_of_day = unix.rem_euclid(SECONDS_PER_DAY);
            format!(
                "{:02}:{:02}:{:02}",
                seconds_of_day / 3600,
                seconds_of_day % 3600 / 60,
                seconds_of_day % 60
            )
        }
    }
}

/// Formats the local hours and minutes of a moment: `13:41`, for "allowed until 13:41".
///
/// @param unix seconds since 1970-01-01 UTC.
/// @return the local time; UTC when Windows cannot convert it.
pub fn format_local_hours_minutes(unix: i64) -> String {
    let clock = format_local_clock(unix);
    clock.get(..5).unwrap_or(&clock).to_owned()
}

/// Turns a moment into the local time of Windows.
///
/// @param unix seconds since 1970-01-01 UTC.
/// @return the local date and time, or None when Windows cannot convert it.
fn local_system_time(unix: i64) -> Option<SYSTEMTIME> {
    let days = unix.div_euclid(SECONDS_PER_DAY);
    let seconds_of_day = unix.rem_euclid(SECONDS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let utc = SYSTEMTIME {
        wYear: u16::try_from(year).ok()?,
        wMonth: u16::try_from(month).ok()?,
        wDayOfWeek: 0,
        wDay: u16::try_from(day).ok()?,
        wHour: u16::try_from(seconds_of_day / 3600).ok()?,
        wMinute: u16::try_from(seconds_of_day % 3600 / 60).ok()?,
        wSecond: u16::try_from(seconds_of_day % 60).ok()?,
        wMilliseconds: 0,
    };
    let mut local = empty_system_time();
    // SAFETY: both pointers point to SYSTEMTIME values that live for the whole call; a null time
    // zone means the current time zone of Windows.
    let converted = unsafe {
        SystemTimeToTzSpecificLocalTime(std::ptr::null(), &raw const utc, &raw mut local)
    };
    (converted != 0).then_some(local)
}

/// A date and time on a calendar, without a time zone (the DOS time of a zip entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarTime {
    pub year: u16,
    /// 1 to 12.
    pub month: u16,
    /// 1 to 31.
    pub day: u16,
    /// 0 to 23.
    pub hour: u16,
    /// 0 to 59.
    pub minute: u16,
    /// 0 to 59.
    pub second: u16,
}

/// A moment in the local time of Windows, as a calendar date and time.
///
/// @param unix seconds since 1970-01-01 UTC.
/// @return the local date and time, or None when Windows cannot convert it.
pub fn local_calendar(unix: i64) -> Option<CalendarTime> {
    let local = local_system_time(unix)?;
    Some(CalendarTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
        second: local.wSecond,
    })
}

/// Reads a calendar date and time as the local time of Windows (with the daylight saving rule
/// of that date).
///
/// @param local the local date and time.
/// @return seconds since 1970-01-01 UTC, or None when it is not a valid date.
pub fn unix_from_local(local: CalendarTime) -> Option<i64> {
    let local_time = SYSTEMTIME {
        wYear: local.year,
        wMonth: local.month,
        wDayOfWeek: 0,
        wDay: local.day,
        wHour: local.hour,
        wMinute: local.minute,
        wSecond: local.second,
        wMilliseconds: 0,
    };
    let mut utc = empty_system_time();
    // SAFETY: both pointers point to SYSTEMTIME values that live for the whole call; a null time
    // zone means the current time zone of Windows.
    let converted = unsafe {
        TzSpecificLocalTimeToSystemTime(std::ptr::null(), &raw const local_time, &raw mut utc)
    };
    (converted != 0).then(|| {
        unix_time(
            i64::from(utc.wYear),
            i64::from(utc.wMonth),
            i64::from(utc.wDay),
            i64::from(utc.wHour),
            i64::from(utc.wMinute),
            i64::from(utc.wSecond),
        )
    })
}

/// The current time in seconds since 1970.
///
/// @return the seconds, or 0 when the clock is before 1970.
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|age| i64::try_from(age.as_secs()).ok())
        .unwrap_or(0)
}

/// The local time of day for log lines: `12:41:07`.
///
/// @return the time.
pub fn local_time_of_day() -> String {
    let time = local_now();
    format!("{:02}:{:02}:{:02}", time.wHour, time.wMinute, time.wSecond)
}

/// The local time in hours and minutes, for "Connection lost at 12:41".
///
/// @return the time.
pub fn local_hours_minutes() -> String {
    let time = local_now();
    format!("{:02}:{:02}", time.wHour, time.wMinute)
}

/// Reads the local time from Windows.
///
/// @return the time.
fn local_now() -> SYSTEMTIME {
    let mut time = empty_system_time();
    // SAFETY: GetLocalTime only writes to the SYSTEMTIME we pass, which lives for the whole call.
    unsafe { GetLocalTime(&raw mut time) };
    time
}

/// A zeroed SYSTEMTIME to be filled by Windows.
///
/// @return the value.
fn empty_system_time() -> SYSTEMTIME {
    SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::{format_minutes, unix_time};

    #[test]
    fn round_trip() {
        assert_eq!(unix_time(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(unix_time(2000, 3, 1, 0, 0, 0), 951_868_800);
        assert_eq!(
            format_minutes(unix_time(2026, 11, 24, 18, 15, 2)),
            "2026-11-24 18:15"
        );
        assert_eq!(
            format_minutes(unix_time(2024, 2, 29, 23, 59, 59)),
            "2024-02-29 23:59"
        );
    }
}
