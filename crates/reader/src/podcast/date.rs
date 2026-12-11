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
    let _ = s;
    todo!("SP-R2")
}

/// `itunes:duration` to seconds: `HH:MM:SS`, `MM:SS` or plain seconds, optionally
/// with a fraction (dropped). In `H:M:S` minutes and seconds must be < 60; in
/// `M:S` seconds must be < 60 and minutes are unbounded (`62:03` = 3723).
/// `None` for empty, non-numeric, negative, more than three parts, or more than
/// [`MAX_DURATION_SECS`].
pub fn parse_itunes_duration(s: &str) -> Option<u32> {
    let _ = s;
    todo!("SP-R2")
}

/// Proleptic Gregorian date of a unix time, `(year, month 1..=12, day 1..=31)`, UTC.
pub fn civil_from_unix(secs: i64) -> (i32, u32, u32) {
    let _ = secs;
    todo!("SP-R2")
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
