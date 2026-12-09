//! Calendar dates for modification times, without a date library.
//!
//! Times are shown in UTC for now; local time comes with the real listings.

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
