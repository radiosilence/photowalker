//! Puts photos on walks.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fmt::{Display, Write},
};

use jiff::{
    SignedDuration, Timestamp,
    civil::DateTime,
    tz::{Offset, TimeZone},
};

use crate::{
    clock::{Clock, length},
    track::{Place, Track},
};

const HOUR_MS: i64 = 3_600_000;

/// How far outside the photos' own times to look for walks: the furthest a
/// clock can be from UTC, and before that, the longest walk that could still
/// have been under way at the first photo.
const ZONE_MS: i64 = 14 * HOUR_MS;
const LONGEST_MS: i64 = 48 * HOUR_MS;

/// How long before the first photo to place, or after the last, one that has
/// its place can still say what the clock was: about a trip.
const TRIP_MS: i64 = 30 * 24 * HOUR_MS;

/// Walks named when none fits, so a wrong clock can be seen for what it is.
const NEAR: usize = 3;

/// A recorded walk, without its points, which cost a request to read.
#[derive(Clone, Debug)]
pub struct Walk {
    pub name: String,
    pub start: i64,
    pub end: i64,
    /// How far ahead of UTC local time was.
    pub offset: Offset,
}

impl Walk {
    /// An instant in the walk's local time.
    pub fn local(&self, at: i64, format: &str) -> String {
        Timestamp::from_millisecond(at)
            .map(|at| self.offset.to_datetime(at).strftime(format).to_string())
            .unwrap_or_default()
    }

    /// When it was, in its local time.
    pub fn when(&self) -> String {
        let start = self.local(self.start, "%-d %b %Y %H:%M");
        format!("{start} to {}", self.local(self.end, "%H:%M"))
    }
}

#[derive(Clone)]
pub struct Photo {
    pub wall: DateTime,
    /// The time zone the camera recorded, if it did.
    pub offset: Option<Offset>,
    /// The camera's model. Photos from different ones say nothing about each
    /// other's clocks.
    pub camera: Option<String>,
    /// It is to be left as it is, and only says something about the clock.
    /// Without these, the photos a first run could not place would be all that
    /// a second had to go by, and could be made to fit.
    pub settled: bool,
}

/// What a camera's clock is said to have been.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Setting {
    /// None works it out.
    pub clock: Option<Clock>,
    /// How far ahead of the right time the camera's clock ran.
    pub fast_ms: i64,
}

pub struct Options {
    /// For every camera that has none of its own.
    pub setting: Setting,
    pub cameras: BTreeMap<Option<String>, Setting>,
    /// How far from a recorded point a photo may be and still take its place.
    pub slack_ms: i64,
    pub home: TimeZone,
}

pub struct Outcome {
    pub placed: Vec<Placed>,
    /// The photos that have their place already and were taken on each walk that
    /// was read, by the walk's position.
    pub settled: BTreeMap<usize, Vec<usize>>,
    /// Those with no place because their walk could not be read.
    pub unread: Vec<usize>,
    /// How many photos were placed and on which walks, or why none was.
    pub found: String,
    /// How the clocks were read, and which walks could not be.
    pub notes: Vec<String>,
    /// How the clock of each camera with a photo to place was read.
    pub readings: Vec<Reading>,
    pub doubts: Vec<Doubt>,
}

impl Outcome {
    /// For a front end that lists no photos.
    pub fn summary(&self) -> String {
        let notes = self.notes.iter().map(String::as_str);
        let lines: Vec<_> = [self.found.as_str()].into_iter().chain(notes).collect();
        lines.join("\n")
    }
}

/// A photo and where it was taken.
pub struct Placed {
    /// Its position in what was asked about.
    pub photo: usize,
    pub place: Place,
    /// The position of the walk it is on.
    pub walk: usize,
    pub at: i64,
}

/// A camera whose photos leave its clock open. Its places are only a guess.
#[derive(Debug, PartialEq)]
pub struct Doubt {
    pub camera: Option<String>,
    /// Those of its photos that were placed.
    pub photos: Vec<usize>,
    /// Each way to read the clock, the one used first.
    pub ways: Vec<Clock>,
    pub fast_ms: i64,
}

/// How a camera's clock was read.
#[derive(Clone, Debug)]
pub struct Reading {
    pub camera: Option<String>,
    /// All of its photos, those that have their place included.
    pub photos: Vec<usize>,
    pub clock: Clock,
    pub fast_ms: i64,
    /// How many of its photos that puts on a walk.
    pub fits: usize,
    /// The other settings it could have been, with how many photos each puts on
    /// a walk, most first.
    pub rivals: Vec<(Clock, usize)>,
    doubted: bool,
}

impl Options {
    fn setting(&self, camera: &Option<String>) -> &Setting {
        self.cameras.get(camera).unwrap_or(&self.setting)
    }

    /// The instants between which a walk with any of the photos to place on it
    /// started, or one that says something about their cameras' clocks. Photos
    /// that have their place can go back years, so only those from around the
    /// same time count.
    pub fn window(&self, photos: &[Photo]) -> Option<(i64, i64)> {
        let utc = |photo: &Photo| {
            let stamp = Offset::UTC.to_timestamp(photo.wall).ok()?;
            Some(stamp.as_millisecond() - self.setting(&photo.camera).fast_ms)
        };
        let wanted = || photos.iter().filter(|photo| !photo.settled);
        let first = wanted().filter_map(utc).min()?;
        let last = wanted().filter_map(utc).max()?;
        let trip = first - TRIP_MS..=last + TRIP_MS;
        let cameras: BTreeSet<_> = wanted().map(|photo| &photo.camera).collect();
        let near: Vec<_> = photos
            .iter()
            .filter(|photo| cameras.contains(&photo.camera))
            .filter_map(utc)
            .filter(|at| trip.contains(at))
            .collect();
        let (first, last) = (near.iter().min()?, near.iter().max()?);
        Some((first - ZONE_MS - LONGEST_MS, last + ZONE_MS))
    }

    /// What a clock that ran right would have shown. A zone's offset depends on
    /// the date, so the error comes off before a zone is applied.
    fn wall(&self, photo: &Photo) -> Option<DateTime> {
        let fast = SignedDuration::from_millis(self.setting(&photo.camera).fast_ms);
        photo.wall.checked_sub(fast).ok()
    }

    fn instant(&self, clock: &Clock, photo: &Photo, walk: &Walk) -> Option<i64> {
        clock.instant(self.wall(photo)?, photo.offset, walk.offset, &self.home)
    }

    fn during(&self, clock: &Clock, photo: &Photo, walk: &Walk) -> bool {
        self.instant(clock, photo, walk)
            .is_some_and(|at| (walk.start - self.slack_ms..=walk.end + self.slack_ms).contains(&at))
    }

    /// Reads the clock of each camera, from all of its
    /// photos and no other's: a phone moves to local time by itself, and says
    /// nothing about the camera beside it.
    fn readings(&self, photos: &[Photo], walks: &[Walk]) -> Vec<Reading> {
        let mut cameras = BTreeMap::<_, Vec<usize>>::new();
        for (i, photo) in photos.iter().enumerate() {
            cameras.entry(&photo.camera).or_default().push(i);
        }
        cameras
            .into_iter()
            .map(|(camera, taken)| self.reading(camera.clone(), taken, photos, walks))
            .collect()
    }

    /// The choice is by count, and photos taken off the walk are counted too,
    /// so they can outvote those on it. Any other likely setting that puts a
    /// photo somewhere else is therefore named, and a clock that missed the
    /// change to or from summer time when it fits more than the one chosen.
    ///
    /// The clock is in doubt when another setting fits as many, when it goes
    /// against the zone a photo recorded, and when only one that is an hour out
    /// fits any: photos taken an hour after the walk look the same.
    fn reading(
        &self,
        camera: Option<String>,
        taken: Vec<usize>,
        photos: &[Photo],
        walks: &[Walk],
    ) -> Reading {
        let fits = |clock: Clock| {
            let on_any = |i: &&usize| walks.iter().any(|w| self.during(&clock, &photos[**i], w));
            let count = taken.iter().filter(on_any).count();
            (clock, count)
        };
        let setting = self.setting(&camera);
        let read = |(clock, fits), rivals, doubted| Reading {
            camera: camera.clone(),
            photos: taken.clone(),
            clock,
            fast_ms: setting.fast_ms,
            fits,
            rivals,
            doubted,
        };
        if let Some(clock) = &setting.clock {
            return read(fits(clock.clone()), Vec::new(), false);
        }
        let likely = Clock::LIKELY.map(fits);
        let wanted = taken.iter().map(|i| &photos[*i]).filter(|p| !p.settled);
        let years: BTreeSet<_> = wanted
            .filter_map(|photo| Some(self.wall(photo)?.year()))
            .collect();
        let unchanged = Clock::unchanged(&self.home, years);
        let unchanged: Vec<_> = unchanged.into_iter().map(fits).collect();
        let hour_out = most(&likely).is_none();
        let Some((clock, count)) = most(&likely).or_else(|| most(&unchanged)) else {
            return read((Clock::Walk(0), 0), Vec::new(), false);
        };
        let differ = |one: &Clock, other: &Clock, photo: &Photo| {
            walks.iter().any(|walk| {
                (self.during(one, photo, walk) || self.during(other, photo, walk))
                    && self.instant(one, photo, walk) != self.instant(other, photo, walk)
            })
        };
        let elsewhere =
            |one: &Clock, other: &Clock| taken.iter().any(|i| differ(one, other, &photos[*i]));
        let unchanged = unchanged
            .into_iter()
            .filter(|(_, others)| *others > count || hour_out && *others == count);
        let mut rivals: Vec<(Clock, usize)> = Vec::new();
        for (rival, others) in likely.into_iter().chain(unchanged) {
            let new = elsewhere(&clock, &rival)
                && rivals.iter().all(|(known, _)| elsewhere(known, &rival));
            if others > 0 && new {
                rivals.push((rival, others));
            }
        }
        rivals.sort_by_key(|(_, others)| Reverse(*others));
        let overruled = taken.iter().map(|i| &photos[*i]).any(|photo| {
            photo.offset.is_some()
                && walks.iter().any(|walk| self.during(&clock, photo, walk))
                && differ(&clock, &Clock::Camera, photo)
        });
        let tied = rivals.first().is_some_and(|(_, others)| *others >= count);
        read((clock, count), rivals, hour_out || overruled || tied)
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
    counts.iter().find(|(_, count)| *count == best).cloned()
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
    // A camera with nothing to place only adds to the count of photos on a
    // walk: how its clock was read is no concern of the user's.
    let (readings, others): (Vec<_>, Vec<_>) = options
        .readings(photos, walks)
        .into_iter()
        .partition(|reading| reading.photos.iter().any(|i| !photos[*i].settled));
    let clocks: Vec<(usize, &Clock)> = readings
        .iter()
        .chain(&others)
        .flat_map(|reading| reading.photos.iter().map(|i| (*i, &reading.clock)))
        .collect();
    let wanted = clocks.iter().filter(|(i, _)| !photos[*i].settled).count();
    // The walk, the place, the moment and how far off the evidence is.
    let mut best: Vec<Option<(usize, Place, i64, i64)>> = vec![None; photos.len()];
    let mut failures = Vec::new();
    let mut unread = BTreeSet::new();
    for (index, walk) in walks.iter().enumerate() {
        let on: Vec<_> = clocks
            .iter()
            .filter(|(i, clock)| options.during(clock, &photos[*i], walk))
            .collect();
        if on.iter().all(|(i, _)| photos[*i].settled) {
            continue;
        }
        let track = match track(index) {
            Ok(track) => track,
            Err(error) => {
                failures.push(error);
                unread.extend(on.iter().map(|(i, _)| *i).filter(|i| !photos[*i].settled));
                continue;
            }
        };
        for (i, clock) in on {
            if let Some(at) = options.instant(clock, &photos[*i], walk)
                && let Some((place, away)) = track.at(at, options.slack_ms)
                && best[*i].is_none_or(|(.., nearest)| away < nearest)
            {
                best[*i] = Some((index, place, at, away));
            }
        }
    }

    unread.retain(|i| best[*i].is_none());
    let mut placed = Vec::new();
    let mut settled = BTreeMap::<_, Vec<_>>::new();
    for (photo, best) in best.into_iter().enumerate() {
        let Some((walk, place, at, _)) = best else {
            continue;
        };
        if photos[photo].settled {
            settled.entry(walk).or_default().push(photo);
        } else {
            placed.push(Placed {
                photo,
                place,
                walk,
                at,
            });
        }
    }
    let failed = failures.len();
    let reason = failures.into_iter().next();
    if placed.is_empty()
        && let Some(reason) = reason
    {
        return Err(reason);
    }
    let known = photos.iter().any(|photo| photo.settled) && readings.iter().any(|r| r.fits > 0);
    let found = if !placed.is_empty() {
        found(wanted, &placed, unread.len(), walks)
    } else if known {
        "No photo without a location was taken during a walk.".into()
    } else {
        nothing(photos, walks, &readings)
    };
    let mut notes = Vec::new();
    if known || !placed.is_empty() {
        let mut alike: Vec<Vec<&Reading>> = Vec::new();
        for reading in &readings {
            match alike.iter_mut().find(|group| {
                group[0].clock == reading.clock && group[0].fast_ms == reading.fast_ms
            }) {
                Some(group) => group.push(reading),
                None => alike.push(vec![reading]),
            }
        }
        for group in &alike {
            notes.push(read_as(group, alike.len() == 1));
        }
    }
    if let Some(reason) = reason {
        notes.push(format!(
            "{} could not be read, so any photos there were left out: {reason}. Run it again later for those.",
            count(failed, "walk")
        ));
    }
    let doubts = readings
        .iter()
        .filter(|reading| reading.doubted)
        .filter_map(|reading| {
            let photos: Vec<_> = placed
                .iter()
                .map(|placed| placed.photo)
                .filter(|photo| reading.photos.contains(photo))
                .collect();
            let rivals = reading.rivals.iter().map(|(rival, _)| rival);
            let ways = [&reading.clock].into_iter().chain(rivals);
            (!photos.is_empty()).then(|| Doubt {
                camera: reading.camera.clone(),
                photos,
                ways: ways.cloned().collect(),
                fast_ms: reading.fast_ms,
            })
        })
        .collect();
    Ok(Outcome {
        placed,
        settled,
        unread: unread.into_iter().collect(),
        found,
        notes,
        readings,
        doubts,
    })
}

fn found(wanted: usize, placed: &[Placed], unread: usize, walks: &[Walk]) -> String {
    let mut text = format!(
        "{} of {} can be placed:",
        placed.len(),
        count(wanted, "photo")
    );
    for (index, walk) in walks.iter().enumerate() {
        let on = placed.iter().filter(|placed| placed.walk == index).count();
        if on > 0 {
            let _ = write!(text, "\n  {}, {}: {on}", walk.name, walk.when());
        }
    }
    if placed.len() + unread < wanted {
        text.push_str("\nThe rest were taken where no walk was being recorded.");
    }
    text
}

/// What was made of the clocks of cameras that were read alike, which are named
/// when others were not.
fn read_as(group: &[&Reading], all: bool) -> String {
    let mut text = if all {
        "Camera clock".into()
    } else {
        let name = |reading: &&Reading| reading.camera.clone().unwrap_or("unnamed camera".into());
        let names: Vec<_> = group.iter().map(name).collect();
        format!("Clock of {}", names.join(", "))
    };
    let _ = write!(text, " read as {}", group[0].clock.describe());
    let fast_ms = group[0].fast_ms;
    if fast_ms != 0 {
        let way = if fast_ms > 0 { "fast" } else { "slow" };
        let _ = write!(text, ", {} {way}", length(fast_ms.abs()));
    }
    text.push('.');
    let mut rivals: Vec<(Clock, usize)> = Vec::new();
    for (rival, fits) in group.iter().flat_map(|reading| &reading.rivals) {
        match rivals.iter_mut().find(|(known, _)| known == rival) {
            Some((_, total)) => *total += fits,
            None => rivals.push((rival.clone(), *fits)),
        }
    }
    if let Some((rival, fits)) = most(&rivals) {
        let _ = write!(
            text,
            " It could also be {}, which fits {}, so check one you remember.",
            rival.describe(),
            count(fits, "photo")
        );
    }
    text
}

fn nothing(photos: &[Photo], walks: &[Walk], readings: &[Reading]) -> String {
    let wanted = || photos.iter().filter(|photo| !photo.settled);
    let (Some(first), Some(last), Some(reading)) = (
        wanted().map(|photo| photo.wall).min(),
        wanted().map(|photo| photo.wall).max(),
        readings.first(),
    ) else {
        return "No photo has a capture time.".into();
    };
    let mut text = format!(
        "No photo was taken during a walk.\nThe camera's clock said {} to {}, read as {}.",
        first.strftime("%-d %b %Y %H:%M"),
        last.strftime("%-d %b %Y %H:%M"),
        reading.clock.describe()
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
        let _ = write!(text, "\n  {}, {}", walk.name, walk.when());
    }
    text
}

fn count(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

fn stamp(at: i64) -> Option<Timestamp> {
    Timestamp::from_millisecond(at).ok()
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
                camera: None,
                settled: false,
                wall: wall(time).expect("time"),
            })
            .collect()
    }

    fn london() -> Options {
        Options {
            setting: Setting::default(),
            cameras: BTreeMap::new(),
            slack_ms: 5 * MINUTE,
            home: TimeZone::get("Europe/London").expect("bundled zones"),
        }
    }

    fn set(clock: Option<Clock>, fast_ms: i64) -> Options {
        Options {
            setting: Setting { clock, fast_ms },
            ..london()
        }
    }

    fn run(photos: &[Photo], walks: &[Walk], options: &Options) -> Outcome {
        let track = |walk: usize| Ok::<_, std::convert::Infallible>(points(&walks[walk]));
        match place(photos, walks, options, track) {
            Ok(outcome) => outcome,
        }
    }

    /// The options for each clock in doubt.
    fn doubts(outcome: &Outcome) -> Vec<Vec<String>> {
        let said = |doubt: &Doubt| {
            let ways = doubt.ways.iter();
            ways.map(|clock| clock.said(doubt.fast_ms)).collect()
        };
        outcome.doubts.iter().map(said).collect()
    }

    fn minutes(outcome: &Outcome) -> Vec<i64> {
        let minute = |placed: &Placed| ((placed.place.latitude - 30.0) * 1000.0).round();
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
        assert!(outcome.summary().contains("the walk's local time"));
    }

    #[test]
    fn a_camera_left_on_home_time_abroad_is_read_as_home() {
        let photos = photos(&["2026-12-15T07:52:00", "2026-12-15T08:42:00"]);
        let outcome = run(&photos, &cairo(), &london());
        assert_eq!(minutes(&outcome), [10, 60]);
        assert!(outcome.summary().contains("home's time zone"));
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
        assert!(outcome.summary().contains("1 of 4 photos"));
    }

    #[test]
    fn a_clock_that_could_be_either_says_so() {
        let walks = [walk("2026-12-15T06:00:00Z", 360, 2)];
        let outcome = run(&photos(&["2026-12-15T09:00:00"]), &walks, &london());
        assert!(outcome.summary().contains("It could also be"));
        assert_eq!(doubts(&outcome), [["--clock walk", "--clock home"]]);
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
                .summary()
                .contains("It could also be the walk's local time, which fits 3 photos")
        );
    }

    #[test]
    fn a_fast_clock_and_a_named_one_are_corrected() {
        let options = set(Clock::parse("+05:30").expect("clock"), 2 * MINUTE);
        let photos = photos(&["2026-12-15T13:24:00"]);
        let outcome = run(&photos, &cairo(), &options);
        assert_eq!(minutes(&outcome), [10]);
        assert!(outcome.summary().contains("UTC+05:30, 2m fast."));
    }

    #[test]
    fn when_nothing_fits_the_nearest_walk_is_named() {
        let photos = photos(&["2026-12-15T18:00:00"]);
        let outcome = run(&photos, &cairo(), &london());
        assert!(outcome.placed.is_empty());
        assert!(
            outcome.summary().contains("15 Dec 2026 09:42 to 10:56"),
            "{}",
            outcome.summary()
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
                .summary()
                .contains("before the clocks last changed, UTC+00, which fits 2 photos"),
            "{}",
            outcome.summary()
        );
        assert_eq!(doubts(&outcome), [["--clock walk", "--clock +00:00"]]);
    }

    #[test]
    fn a_clock_nobody_changed_is_named_when_only_some_photos_came_after() {
        // British summer time ended between the two walks.
        let walks = [
            walk("2025-10-25T11:29:00Z", 37, 1),
            walk("2025-10-26T11:59:00Z", 43, 0),
        ];
        let taken = photos(&["2025-10-25T12:39:00", "2025-10-26T13:09:00"]);
        let outcome = run(&taken, &walks, &london());
        assert_eq!(minutes(&outcome), [10]);
        assert_eq!(doubts(&outcome), [["--clock walk", "--clock +01:00"]]);
        let options = set(Clock::parse("+01:00").expect("clock"), 0);
        let outcome = run(&taken, &walks, &options);
        assert_eq!(minutes(&outcome), [10, 10]);
        assert!(outcome.doubts.is_empty());
    }

    #[test]
    fn photos_placed_before_still_say_what_the_clock_was() {
        // On the walk by local time, and one from the hotel that would be on it
        // by London's.
        let mut taken = photos(&["2026-12-15T09:52:00", "2026-12-15T07:52:00"]);
        taken[0].settled = true;
        let outcome = run(&taken, &cairo(), &london());
        assert!(outcome.placed.is_empty());
        assert!(
            outcome
                .summary()
                .starts_with("No photo without a location was taken during a walk.\nCamera clock read as the walk's local time."),
            "{}",
            outcome.summary()
        );
    }

    #[test]
    fn photos_placed_before_count_towards_a_walk_and_cost_no_request() {
        let [second] = cairo();
        let walks = [walk("2026-12-14T07:42:00Z", 74, 2), second];
        let mut taken = photos(&[
            "2026-12-14T09:52:00",
            "2026-12-15T09:52:00",
            "2026-12-15T10:02:00",
        ]);
        taken[0].settled = true;
        taken[1].settled = true;
        taken[1].camera = Some("Phone".into());
        let outcome = place(&taken, &walks, &london(), |walk| match walk {
            0 => Err("read a walk with no photo to place"),
            _ => Ok(points(&walks[walk])),
        })
        .expect("place");
        assert_eq!(minutes(&outcome), [20]);
        assert_eq!(outcome.settled, BTreeMap::from([(1, vec![1])]));
        assert!(!outcome.summary().contains("Phone"));
    }

    #[test]
    fn each_camera_has_a_clock_of_its_own() {
        let mut taken = photos(&[
            "2026-12-15T09:52:00",
            "2026-12-15T07:52:00",
            "2026-12-15T10:02:00",
        ]);
        for (photo, camera) in taken.iter_mut().zip(["Phone", "X-T4", "Phone"]) {
            photo.camera = Some(camera.into());
        }
        let outcome = run(&taken, &cairo(), &london());
        assert_eq!(minutes(&outcome), [10, 10, 20]);
        assert!(
            outcome
                .summary()
                .contains("Clock of Phone read as the walk's local time.\nClock of X-T4 read as home's time zone."),
            "{}",
            outcome.summary()
        );
    }

    #[test]
    fn a_camera_can_be_told_its_clock_and_the_rest_still_worked_out() {
        // The phone's by Cairo's time, the camera's by London's and an hour
        // fast.
        let mut taken = photos(&["2026-12-15T09:52:00", "2026-12-15T09:02:00"]);
        for (photo, camera) in taken.iter_mut().zip(["Phone", "X-T4"]) {
            photo.camera = Some(camera.into());
        }
        let fast_ms = 60 * MINUTE;
        let clock = Some(Clock::Home);
        let options = Options {
            cameras: BTreeMap::from([(Some("X-T4".into()), Setting { clock, fast_ms })]),
            ..london()
        };
        let outcome = run(&taken, &cairo(), &options);
        assert_eq!(minutes(&outcome), [10, 20]);
        let read: Vec<_> = outcome
            .readings
            .iter()
            .map(|r| r.clock.describe())
            .collect();
        assert_eq!(read, ["the walk's local time", "home's time zone"]);
        assert!(
            outcome
                .summary()
                .contains("Clock of X-T4 read as home's time zone, 1h fast."),
            "{}",
            outcome.summary()
        );
    }

    #[test]
    fn a_zone_is_applied_to_the_date_a_wrong_clock_should_have_shown() {
        // British summer time, on a camera that thought it was January.
        let walks = [walk("2025-10-25T11:29:00Z", 37, 1)];
        let options = set(Some(Clock::Home), -9400 * 24 * 60 * MINUTE);
        let outcome = run(&photos(&["2000-01-30T12:39:00"]), &walks, &options);
        assert_eq!(minutes(&outcome), [10]);
    }

    #[test]
    fn a_camera_whose_photos_do_not_settle_its_clock_is_in_doubt_whatever_the_rest_say() {
        // One photo that is on the walk either way, and two only by home's time.
        let walks = [walk("2026-12-15T06:00:00Z", 360, 2)];
        let mut taken = photos(&[
            "2026-12-15T09:00:00",
            "2026-12-15T06:30:00",
            "2026-12-15T07:00:00",
        ]);
        for (photo, camera) in taken.iter_mut().zip(["GR", "X-T4", "X-T4"]) {
            photo.camera = Some(camera.into());
        }
        let outcome = run(&taken, &walks, &london());
        let doubt = Doubt {
            camera: Some("GR".into()),
            photos: vec![0],
            ways: vec![Clock::Walk(0), Clock::Home],
            fast_ms: 0,
        };
        assert_eq!(outcome.doubts, [doubt]);
        taken[0].settled = true;
        assert!(run(&taken, &walks, &london()).doubts.is_empty());
    }

    #[test]
    fn a_zone_a_photo_recorded_is_not_overruled_in_silence() {
        // From the hotel before the walk, by a phone that knew it was in Cairo.
        // By London's time it would be on the walk.
        let mut taken = photos(&["2026-12-15T07:52:00"]);
        taken[0].offset = Offset::from_seconds(2 * 3600).ok();
        let outcome = run(&taken, &cairo(), &london());
        assert_eq!(doubts(&outcome), [["--clock home"]]);
    }

    #[test]
    fn every_way_a_clock_can_be_read_is_offered() {
        // Six hours, and the camera still in the zone of an earlier trip.
        let walks = [walk("2026-12-15T06:00:00Z", 360, 2)];
        let mut taken = photos(&["2026-12-15T10:30:00"]);
        taken[0].offset = Offset::from_seconds(3 * 3600).ok();
        let outcome = run(&taken, &walks, &london());
        assert_eq!(
            doubts(&outcome),
            [["--clock camera", "--clock walk", "--clock home"]]
        );
    }

    #[test]
    fn a_camera_that_missed_a_clock_change_may_have_older_photos() {
        // Cairo had no summer time in 2022. In 2026 it ended on 30 October.
        let walks = [
            walk("2026-10-28T08:00:00Z", 60, 3),
            walk("2026-10-30T09:00:00Z", 60, 2),
        ];
        let mut taken = photos(&[
            "2022-07-01T12:00:00",
            "2026-10-28T11:10:00",
            "2026-10-30T12:10:00",
        ]);
        taken[0].settled = true;
        let options = Options {
            home: TimeZone::get("Africa/Cairo").expect("bundled zones"),
            ..london()
        };
        let outcome = run(&taken, &walks, &options);
        assert_eq!(doubts(&outcome), [["--clock walk", "--clock +03:00"]]);
    }

    #[test]
    fn a_clock_an_hour_out_is_in_doubt_when_only_that_fits() {
        // An hour after the walk ended, by a camera that was right or by one
        // still on summer time.
        let walks = [walk("2026-12-01T12:00:00Z", 60, 0)];
        let taken = photos(&["2026-12-01T13:30:00", "2026-12-01T13:40:00"]);
        let outcome = run(&taken, &walks, &london());
        assert_eq!(minutes(&outcome), [30, 40]);
        assert_eq!(doubts(&outcome), [["--clock +01:00"]]);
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
                .summary()
                .contains("It could also be the walk's local time, which fits 1 photo"),
            "{}",
            outcome.summary()
        );
    }

    #[test]
    fn walks_are_looked_for_when_the_photos_were_really_taken() {
        let day = 24 * 60 * MINUTE;
        let options = set(None, -day);
        let mut photos = photos(&[
            "2026-07-10T13:00:00",
            "2026-07-01T13:00:00",
            "2026-07-01T13:00:00",
            "2016-07-10T13:00:00",
        ]);
        let (after, before) = options.window(&photos[..1]).expect("window");
        let start = walk("2026-07-11T11:30:00Z", 60, 1).start;
        assert!((after..before).contains(&start));

        // Another day of the trip says what the clock was; another camera's
        // photo says nothing, and one from years ago is too far off.
        for photo in &mut photos[1..] {
            photo.settled = true;
        }
        photos[1].camera = Some("Phone".into());
        let from = |photos: &[Photo]| options.window(photos).expect("window").0;
        assert_eq!(from(&photos[..2]), after);
        assert_eq!(from(&photos), after - 9 * day);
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
            outcome.unread == [0] && outcome.summary().contains("1 walk could not be read"),
            "{}",
            outcome.summary()
        );
        assert!(outcome.summary().contains("no signal"));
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
        assert!(outcome.summary().contains("the camera recorded"));
    }
}
