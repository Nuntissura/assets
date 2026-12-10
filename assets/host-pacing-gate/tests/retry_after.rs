use std::time::Duration;

use host_pacing_gate::parse_retry_after;

// 1994-11-06 08:49:37 UTC, the RFC 9110 example date.
const EXAMPLE_MS: i64 = 784_111_777_000;
// 2026-12-10 12:00:00 UTC.
const NOW_2026: i64 = 1_796_904_000_000;

#[test]
fn the_three_rfc_9110_date_forms_name_the_same_instant() {
    let now = EXAMPLE_MS - 90_000;
    for value in ["Sun, 06 Nov 1994 08:49:37 GMT", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun Nov  6 08:49:37 1994"] {
        assert_eq!(parse_retry_after(value, now), Some(Duration::from_secs(90)), "{value}");
    }
    assert_eq!(parse_retry_after("Sun Nov 16 08:49:37 1994", now), Some(Duration::from_secs(10 * 86_400 + 90)));
    assert_eq!(parse_retry_after("Thu, 29 Feb 2024 00:00:00 GMT", 1_709_164_800_000 - 1_000), Some(Duration::from_secs(1)));
}

#[test]
fn a_past_date_is_zero() {
    assert_eq!(parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", NOW_2026), Some(Duration::ZERO));
    assert_eq!(parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", EXAMPLE_MS), Some(Duration::ZERO));
}

#[test]
fn rfc_850_two_digit_years_follow_the_fifty_year_rule() {
    // From 2026: 94 is 1994 (2094 is more than 50 years ahead), 76 is 2076 (exactly 50), 77 is 1977, 30 is 2030.
    assert_eq!(parse_retry_after("Sunday, 06-Nov-94 08:49:37 GMT", NOW_2026), Some(Duration::ZERO));
    let in_2076 = parse_retry_after("Wednesday, 01-Jan-76 00:00:00 GMT", NOW_2026).unwrap();
    assert_eq!(in_2076, Duration::from_millis((3_345_062_400_000 - NOW_2026) as u64));
    assert_eq!(parse_retry_after("Saturday, 01-Jan-77 00:00:00 GMT", NOW_2026), Some(Duration::ZERO));
    let in_2030 = parse_retry_after("Tuesday, 01-Jan-30 00:00:00 GMT", NOW_2026).unwrap();
    assert_eq!(in_2030, Duration::from_millis((1_893_456_000_000 - NOW_2026) as u64));
    // From 1994 the same 94 is 1994.
    assert_eq!(parse_retry_after("Sunday, 06-Nov-94 08:49:37 GMT", EXAMPLE_MS - 1_000), Some(Duration::from_secs(1)));
}

#[test]
fn delta_seconds_parse_saturating() {
    assert_eq!(parse_retry_after("120", NOW_2026), Some(Duration::from_secs(120)));
    assert_eq!(parse_retry_after("0", NOW_2026), Some(Duration::ZERO));
    assert_eq!(parse_retry_after(" 7 ", NOW_2026), Some(Duration::from_secs(7)));
    assert_eq!(parse_retry_after("18446744073709551615", NOW_2026), Some(Duration::from_secs(u64::MAX)));
    assert_eq!(parse_retry_after("123456789012345678901234567890", NOW_2026), Some(Duration::from_secs(u64::MAX)));
}

#[test]
fn malformed_values_are_none() {
    for value in [
        "",
        "   ",
        "-1",
        "+5",
        "1.5",
        "12a",
        "1 2",
        "soon",
        "sun, 06 Nov 1994 08:49:37 GMT",
        "Sun, 06 nov 1994 08:49:37 GMT",
        "Sun, 06 Nov 1994 08:49:37 UTC",
        "Sun, 06 Nov 1994 08:49:37",
        "Sun, 6 Nov 1994 08:49:37 GMT",
        "Sun, 06 Nov 94 08:49:37 GMT",
        "Sun 06 Nov 1994 08:49:37 GMT",
        "Sun, 32 Nov 1994 08:49:37 GMT",
        "Sun, 31 Nov 1994 08:49:37 GMT",
        "Tue, 29 Feb 2022 08:49:37 GMT",
        "Sun, 06 Nov 1994 24:00:00 GMT",
        "Sun, 06 Nov 1994 08:60:00 GMT",
        "Sun, 06 Nov 1994 8:49:37 GMT",
        "Sun, 00 Nov 1994 08:49:37 GMT",
        "Sun, 06 Foo 1994 08:49:37 GMT",
        "Sun, 06-Nov-94 08:49:37 GMT",
        "Sunday, 06-Nov-1994 08:49:37 GMT",
        "Sunday, 06 Nov 94 08:49:37 GMT",
        "Sun Nov 6 08:49:37 1994",
        "Sun Nov  6 08:49:37 94",
        "Sunday Nov  6 08:49:37 1994",
    ] {
        assert_eq!(parse_retry_after(value, NOW_2026), None, "{value:?}");
    }
}
