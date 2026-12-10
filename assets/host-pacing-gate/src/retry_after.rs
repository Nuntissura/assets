//! `Retry-After` (RFC 9110 section 10.2.3): delta-seconds or an HTTP-date in its three forms.

use std::time::Duration;

const DAY_MS: i64 = 86_400_000;
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const LONG_DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The wait a `Retry-After` value asks for, measured from `now_wall_ms`.
///
/// Delta-seconds (`1*DIGIT`) parse saturating: a value too large for `u64` is `u64::MAX` seconds, left for
/// the caller to clamp. HTTP-dates are accepted as IMF-fixdate, RFC 850 (two-digit years by the RFC 9110
/// 50-year rule) and asctime; they are case-sensitive. A date in the past gives `Duration::ZERO`.
/// Anything else is `None`.
pub fn parse_retry_after(value: &str, now_wall_ms: i64) -> Option<Duration> {
    let value = value.trim_matches(|c| c == ' ' || c == '\t');
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let secs = value
            .bytes()
            .try_fold(0u64, |acc, b| acc.checked_mul(10)?.checked_add(u64::from(b - b'0')))
            .unwrap_or(u64::MAX);
        return Some(Duration::from_secs(secs));
    }
    let at_ms = http_date_ms(value, now_wall_ms)?;
    Some(Duration::from_millis(u64::try_from(at_ms.saturating_sub(now_wall_ms)).unwrap_or(0)))
}

fn http_date_ms(value: &str, now_wall_ms: i64) -> Option<i64> {
    let parts: Vec<&str> = value.split(' ').collect();
    // asctime: "Sun Nov  6 08:49:37 1994" (a one-digit day is padded with a space).
    if parts.len() == 6 && parts[2].is_empty() && parts[3].len() == 1 {
        return asctime(parts[0], parts[1], parts[3], parts[4], parts[5]);
    }
    if parts.len() == 5 && DAYS.contains(&parts[0]) && parts[2].len() == 2 {
        return asctime(parts[0], parts[1], parts[2], parts[3], parts[4]);
    }
    if parts.len() == 6 && parts[5] == "GMT" {
        // IMF-fixdate: "Sun, 06 Nov 1994 08:49:37 GMT".
        let day = parts[0].strip_suffix(',')?;
        if !DAYS.contains(&day) || parts[1].len() != 2 || parts[3].len() != 4 {
            return None;
        }
        return timestamp(number(parts[3])?, month(parts[2])?, number(parts[1])?, parts[4]);
    }
    if parts.len() == 4 && parts[3] == "GMT" {
        // RFC 850: "Sunday, 06-Nov-94 08:49:37 GMT".
        let day = parts[0].strip_suffix(',')?;
        let date: Vec<&str> = parts[1].split('-').collect();
        if !LONG_DAYS.contains(&day) || date.len() != 3 || date[0].len() != 2 || date[2].len() != 2 {
            return None;
        }
        let year = two_digit_year(number(date[2])?, now_wall_ms);
        return timestamp(year, month(date[1])?, number(date[0])?, parts[2]);
    }
    None
}

fn asctime(day: &str, month_name: &str, day_of_month: &str, time: &str, year: &str) -> Option<i64> {
    if !DAYS.contains(&day) || year.len() != 4 {
        return None;
    }
    timestamp(number(year)?, month(month_name)?, number(day_of_month)?, time)
}

/// RFC 9110 section 5.6.7: a two-digit year that appears more than 50 years in the future is the most
/// recent past year with the same last two digits.
fn two_digit_year(yy: i64, now_wall_ms: i64) -> i64 {
    let current = civil_year(now_wall_ms.div_euclid(DAY_MS));
    let candidate = current - current.rem_euclid(100) + yy;
    if candidate > current + 50 {
        candidate - 100
    } else {
        candidate
    }
}

fn number(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn month(name: &str) -> Option<i64> {
    MONTHS.iter().position(|m| *m == name).map(|i| i as i64 + 1)
}

fn timestamp(year: i64, month: i64, day: i64, time: &str) -> Option<i64> {
    let hms: Vec<&str> = time.split(':').collect();
    if hms.len() != 3 || hms.iter().any(|p| p.len() != 2) {
        return None;
    }
    let (h, m, s) = (number(hms[0])?, number(hms[1])?, number(hms[2])?);
    if h > 23 || m > 59 || s > 60 || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * DAY_MS + (h * 3600 + m * 60 + s) * 1000)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The year of a day count since 1970-01-01.
fn civil_year(days: i64) -> i64 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    yoe + era * 400 + i64::from(mp >= 10)
}
