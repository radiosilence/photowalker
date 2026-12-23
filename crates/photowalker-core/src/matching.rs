//! Puts photos on walks.

use std::{
    collections::BTreeMap,
    fmt::{Display, Write},
};

use jiff::{
    Timestamp,
    civil::DateTime,
    tz::{Offset, TimeZone},
};

use crate::{
    clock::Clock,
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

/// A recorded walk, without its points, which cost a request to read.
pub struct Walk {
    pub name: String,
    pub start: i64,
    pub end: i64,
    /// How far ahead of UTC local time was.
    pub offset: Offset,
}

#[derive(Clone, Copy)]
pub struct Photo {
    pub wall: DateTime,
    /// The time zone the camera recorded, if it did.
    pub offset: Option<Offset>,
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
    /// Each photo's place, by its position in what was asked about.
    pub placed: Vec<(usize, Place)>,
    pub summary: String,
}

impl Options {
    /// The instants between which a walk with any of these photos on it
    /// started.
    pub fn window(&self, photos: &[Photo]) -> Option<(i64, i64)> {
        let utc = |photo: &Photo| {
            let stamp = Offset::UTC.to_timestamp(photo.wall).ok()?;
            Some(stamp.as_millisecond() - self.fast_ms)
        };
        let first = photos.iter().filter_map(utc).min()?;
        let last = photos.iter().filter_map(utc).max()?;
        Some((first - ZONE_MS - LONGEST_MS, last + ZONE_MS))
    }

    fn instant(&self, clock: Clock, photo: &Photo, walk: &Walk) -> Option<i64> {
        let at = clock.instant(photo.wall, photo.offset, walk.offset, &self.home)?;
        Some(at - self.fast_ms)
    }

    fn during(&self, clock: Clock, photo: &Photo, walk: &Walk) -> bool {
        self.instant(clock, photo, walk)
            .is_some_and(|at| (walk.start - self.slack_ms..=walk.end + self.slack_ms).contains(&at))
    }

    fn covered(&self, clock: Clock, photos: &[Photo], walks: &[Walk]) -> usize {
        let on_any = |photo: &&Photo| walks.iter().any(|walk| self.during(clock, photo, walk));
        photos.iter().filter(on_any).count()
    }

    /// The camera's clock and, when it is in doubt, the other setting it could
    /// have been, with how many photos that puts on a walk.
    ///
    /// The choice is by count, and photos taken off the walk are counted too,
    /// so they can outvote those on it. Any other likely setting that puts a
    /// photo somewhere else is therefore named, and a clock that missed the
    /// change to or from summer time when it fits more than the one chosen.
    fn clock(&self, photos: &[Photo], walks: &[Walk]) -> (Clock, Option<(Clock, usize)>) {
        if let Some(clock) = self.clock {
            return (clock, None);
        }
        let [likely, unchanged] = Clock::LIKELY.map(|round| {
            let fits = |clock: &Clock| (*clock, self.covered(*clock, photos, walks));
            round.iter().map(fits).collect::<Vec<_>>()
        });
        let Some((clock, fits)) = most(&likely).or_else(|| most(&unchanged)) else {
            return (Clock::Walk(0), None);
        };
        let elsewhere = |rival: Clock| {
            photos.iter().any(|photo| {
                walks.iter().any(|walk| {
                    (self.during(clock, photo, walk) || self.during(rival, photo, walk))
                        && self.instant(clock, photo, walk) != self.instant(rival, photo, walk)
                })
            })
        };
        let rivals: Vec<_> = likely
            .into_iter()
            .chain(unchanged.into_iter().filter(|(_, count)| *count > fits))
            .filter(|(rival, _)| *rival != clock && elsewhere(*rival))
            .collect();
        (clock, most(&rivals))
    }
}

/// The setting that fits most photos, if any fits one; the first of equals,
/// which is the likelier.
fn most(counts: &[(Clock, usize)]) -> Option<(Clock, usize)> {
    let best = counts
        .iter()
        .map(|(_, count)| *count)
        .max()
        .filter(|best| *best > 0)?;
    counts.iter().find(|(_, count)| *count == best).copied()
}

/// `track` reads the points of the walk at a position in `walks`; it is asked
/// only about walks with photos, and once each. One that cannot be read costs
/// only its own photos, and is an error when that leaves none.
pub fn place<E: Display>(
    photos: &[Photo],
    walks: &[Walk],
    options: &Options,
    mut track: impl FnMut(usize) -> Result<Track, E>,
) -> Result<Outcome, E> {
    let (clock, rival) = options.clock(photos, walks);
    let mut best: Vec<Option<(Place, i64, usize)>> = vec![None; photos.len()];
    let mut failures = Vec::new();
    for (index, walk) in walks.iter().enumerate() {
        let on: Vec<usize> = (0..photos.len())
            .filter(|i| options.during(clock, &photos[*i], walk))
            .collect();
        if on.is_empty() {
            continue;
        }
        let track = match track(index) {
            Ok(track) => track,
            Err(error) => {
                failures.push(error);
                continue;
            }
        };
        for i in on {
            if let Some(at) = options.instant(clock, &photos[i], walk)
                && let Some((place, away)) = track.at(at, options.slack_ms)
                && best[i].is_none_or(|(_, nearest, _)| away < nearest)
            {
                best[i] = Some((place, away, index));
            }
        }
    }

    let mut on_walk = BTreeMap::<usize, usize>::new();
    let mut placed = Vec::new();
    for (photo, best) in best.into_iter().enumerate() {
        if let Some((place, _, walk)) = best {
            *on_walk.entry(walk).or_default() += 1;
            placed.push((photo, place));
        }
    }
    let failed = failures.len();
    let reason = failures.into_iter().next();
    if placed.is_empty()
        && let Some(reason) = reason
    {
        return Err(reason);
    }
    let mut summary = if placed.is_empty() {
        nothing(photos, walks, clock)
    } else {
        found(
            photos.len(),
            placed.len(),
            &on_walk,
            walks,
            clock,
            rival,
            options.fast_ms,
        )
    };
    if let Some(reason) = reason {
        let _ = write!(
            summary,
            "\n{} could not be read, so any photos there were left out: {reason}. Go ahead, then run it again for the rest.",
            count(failed, "walk")
        );
    }
    Ok(Outcome { placed, summary })
}

fn found(
    photos: usize,
    placed: usize,
    on_walk: &BTreeMap<usize, usize>,
    walks: &[Walk],
    clock: Clock,
    rival: Option<(Clock, usize)>,
    fast_ms: i64,
) -> String {
    let mut text = format!("{placed} of {} can be placed:\n", count(photos, "photo"));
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
    let _ = write!(text, "Camera clock read as {}", clock.describe());
    if fast_ms != 0 {
        let way = if fast_ms > 0 { "fast" } else { "slow" };
        let _ = write!(text, ", {} s {way}", (fast_ms / 1000).abs());
    }
    text.push('.');
    if let Some((rival, fits)) = rival {
        let _ = write!(
            text,
            " It could also be {}, which fits {} and puts them elsewhere, so check one you remember.",
            rival.describe(),
            count(fits, "photo")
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
        "No photo was taken during a walk.\nThe camera's clock said {} to {}, read as {}.",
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
        text.push_str("\nNo walk was recorded near then.");
    } else {
        text.push_str("\nThe nearest walks, in their local time:");
    }
    for (_, walk) in near.iter().take(NEAR) {
        let _ = write!(text, "\n  {}, {}", walk.name, local(walk));
    }
    text
}

fn count(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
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
            name: "Walk".into(),
            start: start.as_millisecond(),
            end: start.as_millisecond() + minutes * MINUTE,
            offset: Offset::from_seconds(offset * 3600).expect("offset"),
        }
    }

    fn points(walk: &Walk) -> Track {
        let minutes = (walk.end - walk.start) / MINUTE;
        Track::new(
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
        )
    }

    fn photos(times: &[&str]) -> Vec<Photo> {
        times
            .iter()
            .map(|time| Photo {
                offset: None,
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

    fn run(photos: &[Photo], walks: &[Walk], options: &Options) -> Outcome {
        let track = |walk: usize| Ok::<_, std::convert::Infallible>(points(&walks[walk]));
        match place(photos, walks, options, track) {
            Ok(outcome) => outcome,
        }
    }

    fn minutes(outcome: &Outcome) -> Vec<i64> {
        let minute = |(_, place): &(usize, Place)| ((place.latitude - 30.0) * 1000.0).round();
        outcome.placed.iter().map(|p| minute(p) as i64).collect()
    }

    /// 07:42 to 08:56 in London, 09:42 to 10:56 in Cairo.
    fn cairo() -> [Walk; 1] {
        [walk("2026-12-15T07:42:00Z", 74, 2)]
    }

    #[test]
    fn a_camera_set_to_local_time_is_read_as_local() {
        let photos = photos(&["2026-12-15T09:52:00", "2026-12-15T10:42:00"]);
        let outcome = run(&photos, &cairo(), &london());
        assert_eq!(minutes(&outcome), [10, 60]);
        assert!(outcome.summary.contains("the walk's local time"));
    }

    #[test]
    fn a_camera_left_on_home_time_abroad_is_read_as_home() {
        let photos = photos(&["2026-12-15T07:52:00", "2026-12-15T08:42:00"]);
        let outcome = run(&photos, &cairo(), &london());
        assert_eq!(minutes(&outcome), [10, 60]);
        assert!(outcome.summary.contains("home's time zone"));
    }

    #[test]
    fn a_clock_nobody_changed_for_summer_time_is_found() {
        let walks = [walk("2026-07-01T09:00:00Z", 30, 1)];
        let outcome = run(&photos(&["2026-07-01T09:10:00"]), &walks, &london());
        assert_eq!(minutes(&outcome), [10]);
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
        let outcome = run(&photos, &walks, &london());
        assert_eq!(minutes(&outcome), [30]);
        assert!(outcome.summary.contains("1 of 4 photos"));
    }

    #[test]
    fn a_clock_that_could_be_either_says_so() {
        let walks = [walk("2026-12-15T06:00:00Z", 360, 2)];
        let outcome = run(&photos(&["2026-12-15T09:00:00"]), &walks, &london());
        assert!(outcome.summary.contains("It could also be"));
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
        let outcome = run(&photos, &walks, &london());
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
        let outcome = run(&photos, &cairo(), &options);
        assert_eq!(minutes(&outcome), [10]);
    }

    #[test]
    fn when_nothing_fits_the_nearest_walk_is_named() {
        let photos = photos(&["2026-12-15T18:00:00"]);
        let outcome = run(&photos, &cairo(), &london());
        assert!(outcome.placed.is_empty());
        assert!(
            outcome.summary.contains("15 Dec 2026 09:42 to 10:56"),
            "{}",
            outcome.summary
        );
    }

    #[test]
    fn a_walk_recorded_twice_places_a_photo_once_and_reads_no_other_walk() {
        let other = walk("2026-12-14T07:42:00Z", 74, 2);
        let [first] = cairo();
        let [second] = cairo();
        let walks = [other, first, second];
        let outcome = place(
            &photos(&["2026-12-15T09:52:00"]),
            &walks,
            &london(),
            |walk| {
                if walk == 0 {
                    Err("read a walk with no photos")
                } else {
                    Ok(points(&walks[walk]))
                }
            },
        );
        assert_eq!(minutes(&outcome.expect("place")), [10]);
    }

    #[test]
    fn a_clock_an_hour_behind_that_fits_more_is_named() {
        // Summer in London, the camera still on winter time.
        let walks = [walk("2026-07-01T09:00:00Z", 120, 1)];
        let photos = photos(&["2026-07-01T09:30:00", "2026-07-01T10:10:00"]);
        let outcome = run(&photos, &walks, &london());
        assert!(
            outcome
                .summary
                .contains("1 hour behind, which fits 2 photos"),
            "{}",
            outcome.summary
        );
    }

    #[test]
    fn photos_after_a_walk_abroad_cannot_outvote_it_in_silence() {
        let walks = [walk("2026-07-01T14:00:00Z", 120, -4)];
        let photos = photos(&[
            "2026-07-01T10:30:00",
            "2026-07-01T15:10:00",
            "2026-07-01T15:20:00",
            "2026-07-01T15:30:00",
            "2026-07-01T16:10:00",
        ]);
        let outcome = run(&photos, &walks, &london());
        assert!(
            outcome
                .summary
                .contains("It could also be the walk's local time, which fits 1 photo"),
            "{}",
            outcome.summary
        );
    }

    #[test]
    fn walks_are_looked_for_when_the_photos_were_really_taken() {
        let day = 24 * 60 * MINUTE;
        let options = Options {
            fast_ms: -day,
            ..london()
        };
        let photos = photos(&["2026-07-10T13:00:00"]);
        let (after, before) = options.window(&photos).expect("window");
        let start = walk("2026-07-11T11:30:00Z", 60, 1).start;
        assert!((after..before).contains(&start));
    }

    #[test]
    fn a_walk_that_cannot_be_read_costs_only_its_own_photos() {
        let walks = [
            walk("2026-12-14T07:42:00Z", 74, 2),
            cairo().into_iter().next().expect("one"),
        ];
        let photos = photos(&["2026-12-14T09:52:00", "2026-12-15T09:52:00"]);
        let read = |bad: usize| {
            let walks = &walks;
            move |walk: usize| {
                if walk <= bad {
                    Err("no signal")
                } else {
                    Ok(points(&walks[walk]))
                }
            }
        };
        let outcome = place(&photos, &walks, &london(), read(0)).expect("the other");
        assert_eq!(minutes(&outcome), [10]);
        assert!(
            outcome.summary.contains("1 walk could not be read"),
            "{}",
            outcome.summary
        );
        assert!(outcome.summary.contains("no signal"));
        assert_eq!(
            place(&photos, &walks, &london(), read(1)).err(),
            Some("no signal")
        );
    }

    #[test]
    fn the_zone_a_camera_recorded_is_used() {
        let mut photos = photos(&["2026-12-15T02:52:00"]);
        photos[0].offset = Offset::from_seconds(-5 * 3600).ok();
        let outcome = run(&photos, &cairo(), &london());
        assert_eq!(minutes(&outcome), [10]);
        assert!(outcome.summary.contains("the camera recorded"));
    }
}
