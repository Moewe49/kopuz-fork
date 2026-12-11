//! Date and duration parsing for feeds. Feeds are full of sloppy dates; the
//! contract is "give a unix time when it is plausibly a date, else `None`" and
//! never panic.

/// Years outside this range are treated as garbage (`None`).
pub const MIN_YEAR: i32 = 1900;
pub const MAX_YEAR: i32 = 2100;
/// `itunes:duration` above this many seconds (7 days) is treated as garbage.
pub const MAX_DURATION_SECS: u32 = 7 * 24 * 3600;

/// Parses either an RFC 2822 date (RSS `pubDate`: `Mon, 02 Jan 2006 15:04:05 +0000`)
/// or an RFC 3339 / ISO 8601 date (Atom: `2021-07-01T12:30:00Z`) to unix seconds.
///
/// Accepted RFC 2822 variants: weekday optional and not checked, 1- or 2-digit day,
/// 2-digit year (`06` -> 2006, 70..=99 -> 19xx), seconds optional, month names
/// case-insensitive, zones `GMT`/`UT`/`UTC`/`Z`, US names (`EST` -5, `EDT` -4,
/// `CST` -6, `CDT` -5, `MST` -7, `MDT` -6, `PST` -8, `PDT` -7) and `+hhmm`/`-hhmm`;
/// a missing zone means UTC.
/// Accepted ISO variants: `T` or a space between date and time, fraction of a
/// second (dropped), offset `Z`/`+hh:mm`/`+hhmm`, no zone (= UTC), date only
/// (= 00:00:00 UTC).
/// `None` for anything else: empty, impossible day (30 Feb), hour > 23, year
/// outside [`MIN_YEAR`]..=[`MAX_YEAR`]. Surrounding whitespace is ignored.
pub fn parse_feed_date(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let b = s.as_bytes();
    // ISO 8601 / RFC 3339 starts with a 4-digit year followed by '-';
    // everything else is treated as RFC 2822.
    if b.len() > 4 && b[..4].iter().all(u8::is_ascii_digit) && b[4] == b'-' {
        parse_iso(s)
    } else {
        parse_rfc2822(s)
    }
}

/// Reads 1..=`max` ASCII digits at `*i`, advancing the cursor. `None` if there
/// are no digits. `max` must be small so `val` cannot overflow.
fn take_digits(b: &[u8], i: &mut usize, max: usize) -> Option<u32> {
    let start = *i;
    let mut val: u32 = 0;
    while *i < b.len() && b[*i].is_ascii_digit() && *i - start < max {
        val = val * 10 + u32::from(b[*i] - b'0');
        *i += 1;
    }
    if *i == start {
        None
    } else {
        Some(val)
    }
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Days since 1970-01-01, proleptic Gregorian (Hinnant's `days_from_civil`).
/// Inputs are validated to `MIN_YEAR..=MAX_YEAR` before calling, so no overflow.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = if month > 2 { month - 3 } else { month + 9 }; // [0, 11]
    let doy = (153 * mp + 2) / 5 + day - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe - 719_468
}

/// `HH:MM[:SS][.frac]` (fraction dropped), ranges validated. Cursor-based so
/// the caller can require the clock to end where it stops.
fn parse_clock(b: &[u8], i: &mut usize) -> Option<(u32, u32, u32)> {
    let hour = take_digits(b, i, 2)?;
    if *i >= b.len() || b[*i] != b':' {
        return None;
    }
    *i += 1;
    let min = take_digits(b, i, 2)?;
    let mut sec = 0;
    if *i < b.len() && b[*i] == b':' {
        *i += 1;
        sec = take_digits(b, i, 2)?;
    }
    if *i < b.len() && b[*i] == b'.' {
        *i += 1;
        take_digits(b, i, 9)?; // fraction, dropped; must have at least one digit
    }
    if hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    Some((hour, min, sec))
}

fn in_year_range(year: i64) -> bool {
    (MIN_YEAR as i64..=MAX_YEAR as i64).contains(&year)
}

fn unix_from_civil(year: i64, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> Option<i64> {
    let days = days_from_civil(year, i64::from(month), i64::from(day));
    let local = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3600 + i64::from(min) * 60 + i64::from(sec))?;
    Some(local)
}

fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let mut i = 0;
    let year = take_digits(b, &mut i, 4)?;
    if i >= b.len() || b[i] != b'-' {
        return None;
    }
    i += 1;
    let month = take_digits(b, &mut i, 2)?;
    if i >= b.len() || b[i] != b'-' {
        return None;
    }
    i += 1;
    let day = take_digits(b, &mut i, 2)?;

    let year = i64::from(year);
    if !in_year_range(year) || month == 0 || month > 12 || day == 0 || day > days_in_month(year, month) {
        return None;
    }

    let (hour, min, sec);
    if i < b.len() && (b[i] == b'T' || b[i] == b't' || b[i] == b' ') {
        i += 1;
        (hour, min, sec) = parse_clock(b, &mut i)?;
    } else {
        (hour, min, sec) = (0, 0, 0);
    }

    let mut offset: i64 = 0;
    if i < b.len() {
        match b[i] {
            b'Z' | b'z' => i += 1,
            b'+' | b'-' => {
                let neg = b[i] == b'-';
                i += 1;
                let oh = take_digits(b, &mut i, 2)?;
                let om;
                if i < b.len() && b[i] == b':' {
                    i += 1;
                    om = take_digits(b, &mut i, 2)?;
                } else {
                    om = take_digits(b, &mut i, 2)?;
                }
                if oh > 23 || om > 59 {
                    return None;
                }
                offset = i64::from(oh * 3600 + om * 60);
                if neg {
                    offset = -offset;
                }
            }
            _ => return None,
        }
    }
    if i != b.len() {
        return None;
    }

    let local = unix_from_civil(year, month, day, hour, min, sec)?;
    Some(local - offset)
}

fn parse_rfc2822(s: &str) -> Option<i64> {
    let mut tokens: Vec<&str> = s.split_whitespace().collect();
    // Optional, unchecked weekday prefix such as "Mon,". A weekday date without
    // zone has 5 tokens, with zone 6, so the threshold is 5.
    if tokens.len() >= 5 && tokens[0].ends_with(',') {
        tokens.remove(0);
    }
    let (day_s, month_s, year_s, clock_s, zone_s) = match tokens.len() {
        5 => (tokens[0], tokens[1], tokens[2], tokens[3], Some(tokens[4])),
        4 => (tokens[0], tokens[1], tokens[2], tokens[3], None),
        _ => return None,
    };

    let db = day_s.as_bytes();
    let mut di = 0;
    let day = take_digits(db, &mut di, 2)?;
    if di != db.len() {
        return None;
    }
    let month = month_from_name(month_s)?;
    let year = parse_rfc_year(year_s)?;
    let cb = clock_s.as_bytes();
    let mut ci = 0;
    let (hour, min, sec) = parse_clock(cb, &mut ci)?;
    if ci != cb.len() {
        return None;
    }
    let offset = match zone_s {
        Some(z) => parse_rfc_zone(z)?,
        None => 0,
    };

    let year = i64::from(year);
    if !in_year_range(year) || day == 0 || day > days_in_month(year, month) {
        return None;
    }

    let local = unix_from_civil(year, month, day, hour, min, sec)?;
    Some(local - offset)
}

fn month_from_name(name: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    MONTHS
        .iter()
        .position(|m| name.eq_ignore_ascii_case(m))
        .map(|idx| idx as u32 + 1)
}

/// 4-digit year, or 2-digit year pivoted at 70 (`06` -> 2006, `70..=99` -> 19xx).
fn parse_rfc_year(t: &str) -> Option<u32> {
    let b = t.as_bytes();
    if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
        return None;
    }
    match b.len() {
        2 => {
            let n = u32::from(b[0] - b'0') * 10 + u32::from(b[1] - b'0');
            Some(if n < 70 { 2000 + n } else { 1900 + n })
        }
        4 => {
            let mut y = 0u32;
            for &c in b {
                y = y * 10 + u32::from(c - b'0');
            }
            Some(y)
        }
        _ => None,
    }
}

/// Offset seconds east of UTC (`unix = local - offset`).
fn parse_rfc_zone(z: &str) -> Option<i64> {
    let b = z.as_bytes();
    if !b.is_empty() && (b[0] == b'+' || b[0] == b'-') && b.len() == 5 && b[1..].iter().all(u8::is_ascii_digit) {
        let oh = i64::from(u32::from(b[1] - b'0') * 10 + u32::from(b[2] - b'0'));
        let om = i64::from(u32::from(b[3] - b'0') * 10 + u32::from(b[4] - b'0'));
        if oh > 23 || om > 59 {
            return None;
        }
        let off = oh * 3600 + om * 60;
        return Some(if b[0] == b'-' { -off } else { off });
    }
    let hours: i64 = match z.to_ascii_uppercase().as_str() {
        "GMT" | "UT" | "UTC" | "Z" => 0,
        "EST" => -5,
        "EDT" => -4,
        "CST" => -6,
        "CDT" => -5,
        "MST" => -7,
        "MDT" => -6,
        "PST" => -8,
        "PDT" => -7,
        _ => return None,
    };
    Some(hours * 3600)
}

/// `itunes:duration` to seconds: `HH:MM:SS`, `MM:SS` or plain seconds, optionally
/// with a fraction (dropped). In `H:M:S` minutes and seconds must be < 60; in
/// `M:S` seconds must be < 60 and minutes are unbounded (`62:03` = 3723).
/// `None` for empty, non-numeric, negative, more than three parts, or more than
/// [`MAX_DURATION_SECS`].
pub fn parse_itunes_duration(s: &str) -> Option<u32> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    let mut nums: Vec<u64> = Vec::with_capacity(parts.len());
    for part in parts {
        nums.push(parse_duration_part(part)?);
    }
    let secs: u64 = match nums.len() {
        3 => {
            if nums[1] >= 60 || nums[2] >= 60 {
                return None;
            }
            nums[0] * 3600 + nums[1] * 60 + nums[2]
        }
        2 => {
            if nums[1] >= 60 {
                return None;
            }
            nums[0] * 60 + nums[1]
        }
        _ => nums[0],
    };
    if secs > u64::from(MAX_DURATION_SECS) {
        return None;
    }
    Some(secs as u32)
}

/// One `:`-separated duration component: ASCII digits with an optional dropped
/// fraction. Long digit runs are rejected so `val` cannot overflow.
fn parse_duration_part(part: &str) -> Option<u64> {
    let int_part = match part.find('.') {
        Some(idx) => &part[..idx],
        None => part,
    };
    if int_part.is_empty() || int_part.len() > 10 || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut val: u64 = 0;
    for b in int_part.bytes() {
        val = val * 10 + u64::from(b - b'0');
    }
    Some(val)
}

/// Proleptic Gregorian date of a unix time, `(year, month 1..=12, day 1..=31)`, UTC.
pub fn civil_from_unix(secs: i64) -> (i32, u32, u32) {
    let days = secs.div_euclid(86_400);
    // Hinnant's civil_from_days; all intermediate values stay far inside i64
    // for any i64 input.
    let z = days.wrapping_add(719_468);
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + i64::from(m <= 2);
    (i32::try_from(year).unwrap_or(i32::MAX), m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO_REF: i64 = 1_136_214_245; // 2006-01-02 15:04:05 UTC

    #[test]
    fn rfc2822_basic_zones() {
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 15:04:05 +0000"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 15:04:05 GMT"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 15:04:05 UTC"),
            Some(GO_REF)
        );
        assert_eq!(parse_feed_date("Mon, 02 Jan 2006 15:04:05 Z"), Some(GO_REF));
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 16:04:05 +0100"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 10:04:05 EST"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 07:04:05 PST"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 20:34:05 +0530"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 14:04:05 -0100"),
            Some(GO_REF)
        );
    }

    #[test]
    fn rfc2822_negative_offset() {
        // 15:04:05 at -0100 is 16:04:05 UTC
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 15:04:05 -0100"),
            Some(GO_REF + 3600)
        );
    }

    #[test]
    fn rfc2822_variants() {
        assert_eq!(parse_feed_date("02 Jan 2006 15:04:05 +0000"), Some(GO_REF));
        assert_eq!(
            parse_feed_date("Mon, 2 Jan 2006 15:04:05 +0000"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 06 15:04:05 +0000"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Mon, 02 Jan 2006 15:04 +0000"),
            Some(GO_REF - 5)
        );
        assert_eq!(
            parse_feed_date("mon, 02 JAN 2006 15:04:05 +0000"),
            Some(GO_REF)
        );
        assert_eq!(
            parse_feed_date("Fri, 02 Jan 2006 15:04:05 +0000"),
            Some(GO_REF)
        ); // wrong weekday tolerated
        assert_eq!(
            parse_feed_date("  Mon, 02 Jan 2006 15:04:05 +0000\n"),
            Some(GO_REF)
        );
        assert_eq!(parse_feed_date("Mon, 02 Jan 2006 15:04:05"), Some(GO_REF)); // no zone = UTC
    }

    #[test]
    fn rfc2822_two_digit_year_pivot() {
        assert_eq!(
            parse_feed_date("01 Jan 99 00:00:00 +0000"),
            Some(915_148_800)
        ); // 1999
        assert_eq!(parse_feed_date("01 Jan 70 00:00:00 +0000"), Some(0)); // 1970
        assert_eq!(
            parse_feed_date("01 Jan 69 00:00:00 +0000"),
            Some(3_124_224_000)
        ); // 2069
    }

    #[test]
    fn rfc2822_known_dates() {
        assert_eq!(
            parse_feed_date("Sun, 15 Mar 2020 08:00:00 +0000"),
            Some(1_584_259_200)
        );
        assert_eq!(
            parse_feed_date("Thu, 29 Feb 2024 00:00:00 +0000"),
            Some(1_709_164_800)
        );
        assert_eq!(
            parse_feed_date("Fri, 31 Dec 1999 23:59:59 GMT"),
            Some(946_684_799)
        );
        assert_eq!(parse_feed_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_feed_date("Wed, 31 Dec 1969 23:59:59 GMT"), Some(-1));
    }

    #[test]
    fn iso_dates() {
        assert_eq!(parse_feed_date("2021-07-01T12:30:00Z"), Some(1_625_142_600));
        assert_eq!(
            parse_feed_date("2021-07-01T14:30:00+02:00"),
            Some(1_625_142_600)
        );
        assert_eq!(
            parse_feed_date("2021-06-30T12:30:00.500Z"),
            Some(1_625_056_200)
        );
        assert_eq!(
            parse_feed_date("2021-07-01T07:30:00-0500"),
            Some(1_625_142_600)
        );
        assert_eq!(parse_feed_date("2021-07-01 12:30:00"), Some(1_625_142_600));
        assert_eq!(parse_feed_date("2021-07-01T12:30:00"), Some(1_625_142_600));
        assert_eq!(parse_feed_date("2021-07-01"), Some(1_625_097_600));
        assert_eq!(parse_feed_date("1969-12-31T23:59:59Z"), Some(-1));
        assert_eq!(parse_feed_date("2024-02-29T00:00:00Z"), Some(1_709_164_800));
    }

    #[test]
    fn garbage_is_none() {
        for bad in [
            "",
            "   ",
            "yesterday",
            "sometime last week",
            "Mon, 32 Jan 2006 15:04:05 +0000",
            "Mon, 02 Foo 2006 15:04:05 +0000",
            "Mon, 30 Feb 2023 00:00:00 +0000",
            "Mon, 29 Feb 2023 00:00:00 +0000",
            "Mon, 02 Jan 2006 25:04:05 +0000",
            "Mon, 02 Jan 2006 15:61:05 +0000",
            "2021-13-01T00:00:00Z",
            "2021-02-30T00:00:00Z",
            "2021-07-01T12:30:00+25:00",
            "0000-00-00",
            "1800-01-01T00:00:00Z",
            "2500-01-01T00:00:00Z",
            "Mon, 02 Jan 1800 00:00:00 +0000",
            "12345678901234567890",
        ] {
            assert_eq!(parse_feed_date(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn never_panics_on_odd_input() {
        for s in [
            "\u{0}",
            "Mon,",
            ",,,,",
            "99999999999-1-1",
            "2021-07-01T",
            "T",
            "-",
            "+0000",
            "Jan",
        ] {
            let _ = parse_feed_date(s);
        }
        let long = "9".repeat(10_000);
        let _ = parse_feed_date(&long);
    }

    #[test]
    fn duration_forms() {
        assert_eq!(parse_itunes_duration("01:02:03"), Some(3723));
        assert_eq!(parse_itunes_duration("1:02:03"), Some(3723));
        assert_eq!(parse_itunes_duration("62:03"), Some(3723));
        assert_eq!(parse_itunes_duration("00:30"), Some(30));
        assert_eq!(parse_itunes_duration("1830"), Some(1830));
        assert_eq!(parse_itunes_duration("0"), Some(0));
        assert_eq!(parse_itunes_duration(" 12:34 "), Some(754));
    }

    #[test]
    fn duration_fractions_are_dropped() {
        assert_eq!(parse_itunes_duration("1:02:03.500"), Some(3723));
        assert_eq!(parse_itunes_duration("1830.9"), Some(1830));
        assert_eq!(parse_itunes_duration("12:34.5"), Some(754));
    }

    #[test]
    fn duration_garbage_is_none() {
        for bad in [
            "",
            " ",
            "abc",
            "-5",
            "1:2:3:4",
            "1:75",
            "1:60:00",
            "1:00:60",
            "12:",
            ":30",
            "::",
            "1e3",
            "0x10",
            "604801",
            "99999999999999999999",
        ] {
            assert_eq!(parse_itunes_duration(bad), None, "{bad:?}");
        }
        assert_eq!(parse_itunes_duration("604800"), Some(604_800));
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1));
        assert_eq!(civil_from_unix(-1), (1969, 12, 31));
        assert_eq!(civil_from_unix(1_709_164_800), (2024, 2, 29));
        assert_eq!(civil_from_unix(1_584_259_200), (2020, 3, 15));
        assert_eq!(civil_from_unix(946_684_799), (1999, 12, 31));
    }
}
