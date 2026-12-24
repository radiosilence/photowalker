//! What the camera's clock was set to.
//!
//! A camera writes the time its clock showed; only newer ones write the time
//! zone too. Abroad, that clock may have been moved to local time or left at
//! home's, and one read wrongly puts every photo an hour or more along the
//! walk, which looks right until someone checks. So each likely setting is
//! tried, and the one that puts most photos inside a walk is used.

use std::collections::BTreeSet;

use jiff::{
    Span, SpanRound, Unit,
    civil::{DateTime, date},
    fmt::friendly::{Direction, SpanPrinter},
    tz::{Offset, TimeZone},
};

#[derive(Debug, PartialEq, thiserror::Error)]
#[error(
    "{0:?} is not auto, camera, walk, home, an offset such as +02:00 or a time zone such as Africa/Cairo"
)]
pub struct UnknownClock(String);

#[derive(Clone, Debug, PartialEq)]
pub enum Clock {
    /// In the time zone each photo records.
    Camera,
    /// Each walk's own local time, out by this many hours.
    Walk(i8),
    /// The time at home.
    Home,
    /// The time at home as it was before summer time began or ended: this far
    /// from UTC, whatever the date.
    Unchanged(Offset),
    /// Always this far from UTC.
    Fixed(Offset),
    /// The time somewhere else.
    Zone(TimeZone),
}

impl Clock {
    /// The likely settings, likeliest first.
    pub const LIKELY: [Clock; 3] = [Clock::Camera, Clock::Walk(0), Clock::Home];

    /// A clock nobody changed when summer time began or ended. These count
    /// only where none of the likely ones fits a photo: an hour's error could
    /// otherwise win by pulling in photos taken in the pub afterwards.
    pub fn unchanged(home: &TimeZone, years: impl IntoIterator<Item = i16>) -> Vec<Clock> {
        let days = years
            .into_iter()
            .flat_map(|year| [1, 7].map(|m| date(year, m, 1)));
        let offsets: BTreeSet<_> = days
            .filter_map(|day| home.to_timestamp(day.into()).ok())
            .map(|stamp| home.to_offset(stamp))
            .collect();
        let offsets = offsets.into_iter().map(Clock::Unchanged);
        offsets.chain([Clock::Walk(-1), Clock::Walk(1)]).collect()
    }

    /// `auto` is None: the setting is worked out.
    pub fn parse(text: &str) -> Result<Option<Clock>, UnknownClock> {
        Ok(Some(match text {
            "auto" => return Ok(None),
            "camera" => Clock::Camera,
            "walk" => Clock::Walk(0),
            "home" => Clock::Home,
            _ => match offset(text) {
                Some(offset) => Clock::Fixed(offset),
                None => {
                    Clock::Zone(TimeZone::get(text).map_err(|_| UnknownClock(text.to_owned()))?)
                }
            },
        }))
    }

    /// The instant, in Unix milliseconds, at which this clock showed `wall`
    /// on a walk whose local time is `walk` ahead of UTC. None when the photo
    /// does not record the zone this needs.
    pub fn instant(
        &self,
        wall: DateTime,
        camera: Option<Offset>,
        walk: Offset,
        home: &TimeZone,
    ) -> Option<i64> {
        let (stamp, hours) = match self {
            Clock::Camera => (camera?.to_timestamp(wall), 0),
            Clock::Walk(hours) => (walk.to_timestamp(wall), *hours),
            Clock::Home => (home.to_timestamp(wall), 0),
            Clock::Unchanged(offset) | Clock::Fixed(offset) => (offset.to_timestamp(wall), 0),
            Clock::Zone(zone) => (zone.to_timestamp(wall), 0),
        };
        Some(stamp.ok()?.as_millisecond() - i64::from(hours) * 3_600_000)
    }

    pub fn describe(&self) -> String {
        match self {
            Clock::Camera => "the time zone the camera recorded".into(),
            Clock::Walk(0) => "the walk's local time".into(),
            Clock::Walk(hours) => format!(
                "the walk's local time, {} hour {}",
                hours.abs(),
                if *hours < 0 { "behind" } else { "ahead" }
            ),
            Clock::Home => "home's time zone".into(),
            Clock::Unchanged(offset) => {
                format!("home's time from before the clocks last changed, UTC{offset}")
            }
            Clock::Fixed(offset) => format!("UTC{offset}"),
            Clock::Zone(zone) => zone.iana_name().unwrap_or("a time zone").into(),
        }
    }
}

impl Clock {
    /// How to ask for it at a terminal, where the clock also ran fast.
    pub fn said(&self, fast_ms: i64) -> String {
        let (clock, hours) = match self {
            Clock::Camera => ("camera".into(), 0),
            Clock::Walk(hours) => ("walk".into(), *hours),
            Clock::Home => ("home".into(), 0),
            Clock::Unchanged(offset) | Clock::Fixed(offset) => {
                let minutes = offset.seconds() / 60;
                let sign = if minutes < 0 { '-' } else { '+' };
                let (hours, minutes) = (minutes.abs() / 60, minutes.abs() % 60);
                (format!("{sign}{hours:02}:{minutes:02}"), 0)
            }
            Clock::Zone(zone) => (zone.iana_name().unwrap_or("home").into(), 0),
        };
        match fast_ms + i64::from(hours) * 3_600_000 {
            0 => format!("--clock {clock}"),
            // Without spaces, so that it needs no quotes.
            fast => format!("--clock {clock} --fast {}", length(fast).replace(' ', "")),
        }
    }
}

/// `1h 7m 13s`, or `-9400d`.
pub fn length(ms: i64) -> String {
    const PRINTER: SpanPrinter = SpanPrinter::new().direction(Direction::Sign);
    let whole = SpanRound::new().largest(Unit::Day).days_are_24_hours();
    let span = Span::new()
        .try_milliseconds(ms)
        .and_then(|span| span.round(whole));
    span.map_or_else(|_| format!("{ms}ms"), |span| PRINTER.span_to_string(&span))
}

/// `+02:00`, `-3:30` or `0`.
pub fn offset(text: &str) -> Option<Offset> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let (hours, minutes) = digits.split_once(':').unwrap_or((digits, "0"));
    let hours: u8 = hours.parse().ok().filter(|hours| *hours <= 14)?;
    let minutes: u8 = minutes.parse().ok().filter(|minutes| *minutes <= 59)?;
    Offset::from_seconds(sign * (i32::from(hours) * 3600 + i32::from(minutes) * 60)).ok()
}

/// A capture time as Lightroom gives it. Anything after the seconds is
/// dropped: Adobe does not say what zone a suffix would mean, and the clock
/// is worked out from the walks in any case.
pub fn wall(text: &str) -> Option<DateTime> {
    let end = text
        .char_indices()
        .skip("2026-01-01T".len())
        .find(|(_, c)| matches!(c, 'Z' | '+' | '-'))
        .map_or(text.len(), |(at, _)| at);
    text[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_time_is_what_the_clock_showed_whatever_follows_it() {
        let plain = wall("2026-12-15T09:42:01").expect("plain");
        for text in ["2026-12-15T09:42:01Z", "2026-12-15T09:42:01-07:00"] {
            assert_eq!(wall(text).expect(text), plain);
        }
        let fraction = wall("2026-12-15T09:42:01.25+02:00").expect("fraction");
        assert_eq!(fraction.millisecond(), 250);
        assert!(wall("").is_none() && wall("yesterday").is_none());
    }

    #[test]
    fn offsets_parse_with_their_sign() {
        let parse = |text| match Clock::parse(text) {
            Ok(Some(Clock::Fixed(offset))) => Some(offset.seconds()),
            _ => None,
        };
        assert_eq!(parse("+02:00"), Some(7200));
        assert_eq!(parse("-0:30"), Some(-1800));
        assert_eq!(parse("0"), Some(0));
        assert_eq!(parse("+25:00"), None);
        assert!(Clock::parse("Cairo").is_err());
    }

    #[test]
    fn a_length_of_time_reads_as_it_would_be_typed() {
        let out: i64 = 4_033_000;
        assert_eq!(length(out), "1h 7m 13s");
        assert_eq!(length(-9400 * 86_400_000), "-9400d");
        assert_eq!(Clock::Walk(1).said(0), "--clock walk --fast 1h");
        assert_eq!(Clock::Walk(-1).said(-60_000), "--clock walk --fast -1h1m");
    }

    #[test]
    fn a_clock_can_be_named_by_its_time_zone() {
        let clock = Clock::parse("Africa/Cairo").expect("zone").expect("named");
        let at = wall("2026-07-01T12:00:00").expect("time");
        let home = TimeZone::get("Europe/London").expect("zone");
        let instant = |clock: Clock| clock.instant(at, None, Offset::UTC, &home);
        assert_eq!(clock.describe(), "Africa/Cairo");
        assert_eq!(
            instant(clock),
            instant(Clock::Fixed(offset("+03:00").expect("offset")))
        );
    }

    #[test]
    fn a_clock_an_hour_ahead_showed_the_time_an_hour_early() {
        let at = wall("2026-07-01T12:00:00").expect("time");
        let instant = |clock: Clock| {
            clock
                .instant(at, None, Offset::UTC, &TimeZone::UTC)
                .expect("instant")
        };
        assert_eq!(instant(Clock::Walk(0)) - instant(Clock::Walk(1)), 3_600_000);
    }
}
