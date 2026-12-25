//! How the app writes a time or a length, one way everywhere: the transport,
//! the ruler, a card, a chip and a message. A song of three hours read
//! "180:00.0" on the transport, "180:00" in the inspector and "3:00:00" on
//! its card and the ruler.

use std::time::Duration;

/// A time on a clock, to the second it is in: "0:39", "12:05", and from an
/// hour on "1:02:03". A negative one reads as 0.
pub fn format_clock_ms(milliseconds: i64) -> String {
    let seconds = milliseconds.max(0) / 1000;
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// [`format_clock_ms`] and the tenth of a second it is in: "1:01.5". Never
/// one not yet reached.
pub fn format_clock_tenths(milliseconds: i64) -> String {
    let tenth = milliseconds.max(0) % 1000 / 100;
    format!("{}.{tenth}", format_clock_ms(milliseconds))
}

/// How long something is: as the clock reads its end ([`format_clock_ms`]),
/// but for what is shorter than a second to the tenth, and never less than
/// one: a song of 50 ms read "0:00", as an empty one does.
pub fn format_length_ms(milliseconds: i64) -> String {
    match milliseconds {
        1..=999 => format_clock_tenths(milliseconds.max(100)),
        _ => format_clock_ms(milliseconds),
    }
}

/// [`format_clock_ms`] of a [`Duration`].
pub fn format_clock(duration: Duration) -> String {
    format_clock_ms(i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_minutes_and_seconds_and_hours_once_it_has_any() {
        assert_eq!(format_clock_ms(0), "0:00");
        assert_eq!(format_clock_ms(-5000), "0:00");
        assert_eq!(format_clock_ms(61_999), "1:01");
        assert_eq!(format_clock_ms(3_599_999), "59:59");
        assert_eq!(format_clock_ms(3_600_000), "1:00:00");
        assert_eq!(format_clock_ms(6_000_000), "1:40:00");
        assert_eq!(format_clock(Duration::from_millis(59_500)), "0:59");
        assert_eq!(format_clock(Duration::from_secs(90_061)), "25:01:01");
    }

    #[test]
    fn a_tenth_is_never_one_not_yet_reached() {
        assert_eq!(format_clock_tenths(-5), "0:00.0");
        assert_eq!(format_clock_tenths(59_999), "0:59.9");
        assert_eq!(format_clock_tenths(10_800_000), "3:00:00.0");
    }

    #[test]
    fn a_length_under_a_second_does_not_read_as_none() {
        assert_eq!(format_length_ms(-5), "0:00");
        assert_eq!(format_length_ms(0), "0:00");
        assert_eq!(format_length_ms(1), "0:00.1");
        assert_eq!(format_length_ms(50), "0:00.1");
        assert_eq!(format_length_ms(990), "0:00.9");
        assert_eq!(format_length_ms(1000), "0:01");
        assert_eq!(format_length_ms(9_000_000), "2:30:00");
    }
}
