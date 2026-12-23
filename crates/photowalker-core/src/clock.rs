//! What the camera's clock was set to.
//!
//! A camera writes the time its clock showed; only newer ones write the time
//! zone too. Abroad, that clock may have been moved to local time or left at
//! home's, and one read wrongly puts every photo an hour or more along the
//! walk, which looks right until someone checks. So each likely setting is
//! tried, and the one that puts most photos inside a walk is used.

use jiff::{
    civil::DateTime,
    tz::{Offset, TimeZone},
};

#[derive(Debug, PartialEq, thiserror::Error)]
#[error("{0:?} is not auto, camera, walk, home or an offset such as +02:00")]
pub struct UnknownClock(String);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clock {
    /// In the time zone each photo records.
    Camera,
    /// Each walk's own local time, out by this many hours.
    Walk(i8),
    /// The time where this computer is, out by this many hours.
    Home(i8),
    /// Always this far from UTC.
    Fixed(Offset),
}

impl Clock {
    /// The likely settings, likeliest first, in two rounds: the second is a
    /// clock nobody changed when summer time began or ended, and counts only
    /// where the first finds nothing. An hour's error could otherwise win by
    /// pulling in photos taken in the pub afterwards.
    pub const LIKELY: [&'static [Clock]; 2] = [
        &[Clock::Camera, Clock::Walk(0), Clock::Home(0)],
        &[
            Clock::Walk(-1),
            Clock::Walk(1),
            Clock::Home(-1),
            Clock::Home(1),
        ],
    ];

    /// `auto` is None: the setting is worked out.
    pub fn parse(text: &str) -> Result<Option<Clock>, UnknownClock> {
        Ok(Some(match text {
            "auto" => return Ok(None),
            "camera" => Clock::Camera,
            "walk" => Clock::Walk(0),
            "home" => Clock::Home(0),
            _ => Clock::Fixed(offset(text).ok_or_else(|| UnknownClock(text.to_owned()))?),
        }))
    }

    /// The instant, in Unix milliseconds, at which this clock showed `wall`
    /// on a walk whose local time is `walk` ahead of UTC. None when the photo
    /// does not record the zone this needs.
    pub fn instant(
        self,
        wall: DateTime,
        camera: Option<Offset>,
        walk: Offset,
        home: &TimeZone,
    ) -> Option<i64> {
        let (stamp, hours) = match self {
            Clock::Camera => (camera?.to_timestamp(wall), 0),
            Clock::Walk(hours) => (walk.to_timestamp(wall), hours),
            Clock::Home(hours) => (home.to_timestamp(wall), hours),
            Clock::Fixed(offset) => (offset.to_timestamp(wall), 0),
        };
        Some(stamp.ok()?.as_millisecond() - i64::from(hours) * 3_600_000)
    }

    pub fn describe(self) -> String {
        let out = |hours: i8| match hours {
            0 => String::new(),
            h if h < 0 => format!(", {} hour behind", -h),
            h => format!(", {h} hour ahead"),
        };
        match self {
            Clock::Camera => "the time zone the camera recorded".into(),
            Clock::Walk(hours) => format!("the walk's local time{}", out(hours)),
            Clock::Home(hours) => format!("this computer's time zone{}", out(hours)),
            Clock::Fixed(offset) => format!("UTC{offset}"),
        }
    }
}

/// `+02:00`, `-3:30` or `0`.
fn offset(text: &str) -> Option<Offset> {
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
        assert_eq!(parse("Cairo"), None);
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
