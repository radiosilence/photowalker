//! Puts photos on walks.

use std::{cmp::Reverse, collections::BTreeMap, fmt::Write};

use anyhow::Result;
use jiff::{
    Timestamp,
    civil::DateTime,
    tz::{Offset, TimeZone},
};

use crate::{
    clock::Clock,
    strava::Walk,
    track::{Place, Track},
};

const HOUR_MS: i64 = 3_600_000;

/// How far outside the photos' own times to look for walks: the furthest a
/// clock can be from UTC, and before that, the longest walk that could still
/// have been under way at the first photo.
const ZONE_MS: i64 = 14 * HOUR_MS;
const LONGEST_MS: i64 = 48 * HOUR_MS;

/// Walks named when none fits, so a wrong clock can be seen for what it is.
const NEAR: usize = 3;

pub struct Photo {
    pub id: String,
    pub wall: DateTime,
}

pub struct Options {
    /// None works it out.
    pub clock: Option<Clock>,
    /// How far ahead of the right time the camera's clock ran.
    pub fast_ms: i64,
    /// How far from a recorded point a photo may be and still take its place.
    pub slack_ms: i64,
    pub home: TimeZone,
}

pub struct Outcome {
    pub placed: Vec<(String, Place)>,
    pub summary: String,
}

/// The instants between which a walk with any of these photos on it started.
pub fn window(photos: &[Photo]) -> Option<(i64, i64)> {
    let utc = |photo: &Photo| {
        let stamp = Offset::UTC.to_timestamp(photo.wall).ok()?;
        Some(stamp.as_millisecond())
    };
    let first = photos.iter().filter_map(utc).min()?;
    let last = photos.iter().filter_map(utc).max()?;
    Some((first - ZONE_MS - LONGEST_MS, last + ZONE_MS))
}

impl Options {
    fn instant(&self, clock: Clock, photo: &Photo, walk: &Walk) -> Result<i64> {
        Ok(clock.instant(photo.wall, walk.offset, &self.home)? - self.fast_ms)
    }

    fn during(&self, clock: Clock, photo: &Photo, walk: &Walk) -> bool {
        self.instant(clock, photo, walk)
            .is_ok_and(|at| (walk.start - self.slack_ms..=walk.end + self.slack_ms).contains(&at))
    }

    fn covered(&self, clock: Clock, photos: &[Photo], walks: &[Walk]) -> usize {
        let on_any = |photo: &&Photo| walks.iter().any(|walk| self.during(clock, photo, walk));
        photos.iter().filter(on_any).count()
    }

    /// The camera's clock and, when the choice was close, the other setting it
    /// could have been, with how many photos that puts on a walk. One photo
    /// from the hotel can tip a close choice the wrong way.
    fn clock(&self, photos: &[Photo], walks: &[Walk]) -> (Clock, Option<(Clock, usize)>) {
        if let Some(clock) = self.clock {
            return (clock, None);
        }
        for round in Clock::LIKELY {
            let mut fits: Vec<_> = round
                .iter()
                .map(|clock| (*clock, self.covered(*clock, photos, walks)))
                .filter(|(_, count)| *count > 0)
                .collect();
            // Stable, so the likelier of two equals stays first.
            fits.sort_by_key(|(_, count)| Reverse(*count));
            let mut fits = fits.into_iter();
            let Some((clock, best)) = fits.next() else {
                continue;
            };
            let elsewhere = |rival: Clock| {
                photos.iter().any(|photo| {
                    walks.iter().any(|walk| {
                        self.during(clock, photo, walk)
                            && self.instant(clock, photo, walk).ok()
                                != self.instant(rival, photo, walk).ok()
                    })
                })
            };
            let rival = fits.find(|(rival, count)| count * 4 >= best * 3 && elsewhere(*rival));
            return (clock, rival);
        }
        (Clock::Walk(0), None)
    }
}

/// `track` reads a walk's points; it is asked only about walks with photos.
pub fn place(
    photos: &[Photo],
    walks: &[Walk],
    options: &Options,
    mut track: impl FnMut(&Walk) -> Result<Track>,
) -> Result<Outcome> {
    let (clock, rival) = options.clock(photos, walks);
    let mut best: Vec<Option<(Place, i64, usize)>> = vec![None; photos.len()];
    for (index, walk) in walks.iter().enumerate() {
        let on: Vec<usize> = (0..photos.len())
            .filter(|i| options.during(clock, &photos[*i], walk))
            .collect();
        if on.is_empty() {
            continue;
        }
        let track = track(walk)?;
        for i in on {
            let at = options.instant(clock, &photos[i], walk)?;
            if let Some((place, away)) = track.at(at, options.slack_ms)
                && best[i].is_none_or(|(_, nearest, _)| away < nearest)
            {
                best[i] = Some((place, away, index));
            }
        }
    }

    let mut on_walk = BTreeMap::<usize, usize>::new();
    let mut placed = Vec::new();
    for (photo, best) in photos.iter().zip(best) {
        if let Some((place, _, walk)) = best {
            *on_walk.entry(walk).or_default() += 1;
            placed.push((photo.id.clone(), place));
        }
    }
    let summary = if placed.is_empty() {
        nothing(photos, walks, clock)
    } else {
        found(photos.len(), placed.len(), &on_walk, walks, clock, rival)
    };
    Ok(Outcome { placed, summary })
}

fn found(
    photos: usize,
    placed: usize,
    on_walk: &BTreeMap<usize, usize>,
    walks: &[Walk],
    clock: Clock,
    rival: Option<(Clock, usize)>,
) -> String {
    let mut text = format!("{placed} of {} can be placed:\n", count(photos));
    for (walk, photos) in on_walk {
        let walk = &walks[*walk];
        let _ = writeln!(text, "  {}, {}: {photos}", walk.name, local(walk));
    }
    if placed < photos {
        let _ = writeln!(
            text,
            "The rest were taken where no walk was being recorded."
        );
    }
    let _ = write!(text, "Camera clock read as {}.", clock.describe());
    if let Some((rival, fits)) = rival {
        let _ = write!(
            text,
            " It could also be {}, which fits {} and puts them elsewhere, so check one you remember.",
            rival.describe(),
            count(fits)
        );
    }
    text
}

fn nothing(photos: &[Photo], walks: &[Walk], clock: Clock) -> String {
    let (Some(first), Some(last)) = (
        photos.iter().map(|photo| photo.wall).min(),
        photos.iter().map(|photo| photo.wall).max(),
    ) else {
        return "No photo has a capture time.".into();
    };
    let mut text = format!(
        "No photo was taken during a walk on Strava.\nThe camera's clock said {} to {}, read as {}.",
        first.strftime("%-d %b %Y %H:%M"),
        last.strftime("%-d %b %Y %H:%M"),
        clock.describe()
    );
    let mut near: Vec<_> = walks
        .iter()
        .filter_map(|walk| {
            let start = Offset::UTC
                .to_timestamp(walk.offset.to_datetime(stamp(walk.start)?))
                .ok()?
                .as_millisecond();
            let first = Offset::UTC.to_timestamp(first).ok()?.as_millisecond();
            Some(((start - first).abs(), walk))
        })
        .collect();
    near.sort_by_key(|(away, _)| *away);
    if near.is_empty() {
        text.push_str("\nStrava has no walk near then. Has the watch synced?");
    } else {
        text.push_str("\nThe nearest walks, in their local time:");
    }
    for (_, walk) in near.iter().take(NEAR) {
        let _ = write!(text, "\n  {}, {}", walk.name, local(walk));
    }
    text
}

fn count(photos: usize) -> String {
    format!("{photos} photo{}", if photos == 1 { "" } else { "s" })
}

fn stamp(at: i64) -> Option<Timestamp> {
    Timestamp::from_millisecond(at).ok()
}

fn local(walk: &Walk) -> String {
    let show = |at, format| {
        stamp(at)
            .map(|at| walk.offset.to_datetime(at).strftime(format).to_string())
            .unwrap_or_default()
    };
    format!(
        "{} to {}",
        show(walk.start, "%-d %b %Y %H:%M"),
        show(walk.end, "%H:%M")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::wall;

    const MINUTE: i64 = 60_000;

    /// A walk that goes north a thousandth of a degree a minute.
    fn walk(start: &str, minutes: i64, offset: i32) -> Walk {
        let start: Timestamp = start.parse().expect("start");
        Walk {
            id: 1,
            name: "Walk".into(),
            start: start.as_millisecond(),
            end: start.as_millisecond() + minutes * MINUTE,
            offset: Offset::from_seconds(offset * 3600).expect("offset"),
        }
    }

    fn points(walk: &Walk) -> Result<Track> {
        let minutes = (walk.end - walk.start) / MINUTE;
        Ok(Track::new(
            (0..=minutes)
                .map(|minute| {
                    let place = Place {
                        latitude: 30.0 + minute as f64 / 1000.0,
                        longitude: 31.0,
                        altitude: None,
                    };
                    (walk.start + minute * MINUTE, place)
                })
                .collect(),
        ))
    }

    fn photos(times: &[&str]) -> Vec<Photo> {
        times
            .iter()
            .enumerate()
            .map(|(id, time)| Photo {
                id: id.to_string(),
                wall: wall(time).expect("time"),
            })
            .collect()
    }

    fn london() -> Options {
        Options {
            clock: None,
            fast_ms: 0,
            slack_ms: 5 * MINUTE,
            home: TimeZone::get("Europe/London").expect("bundled zones"),
        }
    }

    fn minutes(outcome: &Outcome) -> Vec<i64> {
        let minute = |(_, place): &(String, Place)| ((place.latitude - 30.0) * 1000.0).round();
        outcome.placed.iter().map(|p| minute(p) as i64).collect()
    }

    /// 07:42 to 08:56 in London, 09:42 to 10:56 in Cairo.
    fn cairo() -> [Walk; 1] {
        [walk("2026-12-15T07:42:00Z", 74, 2)]
    }

    #[test]
    fn a_camera_set_to_local_time_is_read_as_local() {
        let photos = photos(&["2026-12-15T09:52:00", "2026-12-15T10:42:00"]);
        let outcome = place(&photos, &cairo(), &london(), points).expect("place");
        assert_eq!(minutes(&outcome), [10, 60]);
        assert!(outcome.summary.contains("the walk's local time"));
    }

    #[test]
    fn a_camera_left_on_home_time_abroad_is_read_as_home() {
        let photos = photos(&["2026-12-15T07:52:00", "2026-12-15T08:42:00"]);
        let outcome = place(&photos, &cairo(), &london(), points).expect("place");
        assert_eq!(minutes(&outcome), [10, 60]);
        assert!(outcome.summary.contains("this computer's time zone"));
    }

    #[test]
    fn a_clock_nobody_changed_for_summer_time_is_found() {
        let walks = [walk("2026-07-01T09:00:00Z", 30, 1)];
        let outcome = place(&photos(&["2026-07-01T09:10:00"]), &walks, &london(), points);
        assert_eq!(minutes(&outcome.expect("place")), [10]);
    }

    #[test]
    fn photos_from_the_pub_afterwards_do_not_shift_the_clock() {
        let walks = [walk("2026-12-01T12:00:00Z", 60, 0)];
        let photos = photos(&[
            "2026-12-01T12:30:00",
            "2026-12-01T13:20:00",
            "2026-12-01T13:30:00",
            "2026-12-01T13:40:00",
        ]);
        let outcome = place(&photos, &walks, &london(), points).expect("place");
        assert_eq!(minutes(&outcome), [30]);
        assert!(outcome.summary.contains("1 of 4 photos"));
    }

    #[test]
    fn a_clock_that_could_be_either_says_so() {
        let walks = [walk("2026-12-15T06:00:00Z", 360, 2)];
        let outcome = place(&photos(&["2026-12-15T09:00:00"]), &walks, &london(), points);
        assert!(outcome.expect("place").summary.contains("It could also be"));
    }

    #[test]
    fn one_photo_from_the_hotel_does_not_tip_the_clock_in_silence() {
        // Local time, 08:00 to 14:00, and one photo taken before setting off.
        // Read as London time, that one lands on the walk too.
        let walks = [walk("2026-12-15T06:00:00Z", 360, 2)];
        let photos = photos(&[
            "2026-12-15T06:30:00",
            "2026-12-15T08:30:00",
            "2026-12-15T09:30:00",
            "2026-12-15T11:30:00",
        ]);
        let outcome = place(&photos, &walks, &london(), points).expect("place");
        assert!(
            outcome
                .summary
                .contains("It could also be the walk's local time, which fits 3 photos")
        );
    }

    #[test]
    fn a_fast_clock_and_a_named_one_are_corrected() {
        let options = Options {
            clock: Clock::parse("+05:30").expect("clock"),
            fast_ms: 2 * MINUTE,
            ..london()
        };
        let photos = photos(&["2026-12-15T13:24:00"]);
        let outcome = place(&photos, &cairo(), &options, points).expect("place");
        assert_eq!(minutes(&outcome), [10]);
    }

    #[test]
    fn when_nothing_fits_the_nearest_walk_is_named() {
        let photos = photos(&["2026-12-15T18:00:00"]);
        let outcome = place(&photos, &cairo(), &london(), points).expect("place");
        assert!(outcome.placed.is_empty());
        assert!(
            outcome.summary.contains("15 Dec 2026 09:42 to 10:56"),
            "{}",
            outcome.summary
        );
    }

    #[test]
    fn a_walk_recorded_twice_places_a_photo_once_and_reads_no_other_walk() {
        let mut other = walk("2026-12-14T07:42:00Z", 74, 2);
        other.id = 9;
        let [first] = cairo();
        let [second] = cairo();
        let walks = [other, first, second];
        let outcome = place(
            &photos(&["2026-12-15T09:52:00"]),
            &walks,
            &london(),
            |walk| {
                assert_ne!(walk.id, 9, "read a walk with no photos");
                points(walk)
            },
        );
        assert_eq!(minutes(&outcome.expect("place")), [10]);
    }
}
