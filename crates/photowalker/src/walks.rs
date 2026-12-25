//! Where walks come from: track files when any are named, and Strava when not.
//! Every front end places photos through here.

use std::{
    collections::BTreeMap,
    fs,
    ops::ControlFlow,
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use jiff::{SignedDuration, Span, SpanRelativeTo, tz::TimeZone};
use photowalker_core::{
    matching::{self, Options, Outcome, Photo, Setting, Walk},
    trackfile,
};

use crate::{
    cache::Cache,
    credentials::Credentials,
    strava::{Activity, Strava, Streams},
};

/// How many walks may fail to download before the rest are not asked for.
const PATIENCE: usize = 3;

/// How long a list of walks is gone by. One recorded since is not on it.
const FRESH: Duration = Duration::from_secs(60 * 60);

/// How many seconds from a recorded point a photo may be, unless told.
pub const SLACK: u32 = 300;

/// What to go by in placing photos.
#[derive(Clone)]
pub struct Matching {
    /// Files to use instead of Strava.
    pub tracks: Vec<PathBuf>,
    /// The clock of every camera that has none of its own in `cameras`.
    pub setting: Setting,
    pub cameras: BTreeMap<Option<String>, Setting>,
    /// None is `home`.
    pub home: Option<TimeZone>,
    pub slack: u32,
}

impl Default for Matching {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            setting: Setting::default(),
            cameras: BTreeMap::new(),
            home: None,
            slack: SLACK,
        }
    }
}

/// Home's time zone: this computer's when Strava was first connected, or else
/// now. A sign-in that cannot be read is no reason to fail when files are used.
pub fn home() -> TimeZone {
    let saved = || TimeZone::get(&Credentials::load().ok()??.home?).ok();
    saved().unwrap_or_else(TimeZone::system)
}

/// How fast a clock ran, in seconds or as `1h 2m`; negative for slow.
pub fn duration(text: &str) -> Result<SignedDuration, jiff::Error> {
    match text.parse() {
        Ok(seconds) => Ok(SignedDuration::from_secs(seconds)),
        // A clock that lost its date can be days out.
        Err(_) => text
            .parse::<Span>()?
            .to_duration(SpanRelativeTo::days_are_24_hours()),
    }
}

/// What is under way, for a front end to show. It answers whether to go on: a
/// walk is a request that may take a while, and it may no longer want them.
pub enum Doing<'a> {
    Asking,
    Reading(&'a Walk),
}

/// The walks Strava last listed, so that a front end which places the same
/// photos again, by another clock, asks for no list twice.
#[derive(Default)]
pub struct Listed(Option<List>);

struct List {
    after: i64,
    before: i64,
    at: Instant,
    walks: Vec<(Activity, Walk)>,
}

impl Listed {
    /// Those that started between two instants.
    fn between(&self, after: i64, before: i64) -> Option<(Vec<Activity>, Vec<Walk>)> {
        let list = self.0.as_ref()?;
        let fresh = list.at.elapsed() < FRESH;
        (fresh && list.after <= after && before <= list.before).then(|| {
            let started = |(_, walk): &&(_, Walk)| (after..=before).contains(&walk.start);
            list.walks.iter().filter(started).cloned().unzip()
        })
    }
}

/// What came of looking for photos on walks.
pub struct Matched {
    pub outcome: Outcome,
    pub walks: Vec<Walk>,
    /// What else Strava says of each walk; empty when they came from files.
    pub activities: Vec<Activity>,
}

impl Matching {
    pub fn place(
        &self,
        photos: &[Photo],
        listed: &mut Listed,
        doing: &mut dyn FnMut(Doing) -> ControlFlow<()>,
    ) -> Result<Matched> {
        let options = Options {
            setting: self.setting.clone(),
            cameras: self.cameras.clone(),
            slack_ms: i64::from(self.slack) * 1000,
            home: self.home.clone().unwrap_or_else(home),
        };
        if self.tracks.is_empty() {
            on_strava(photos, &options, listed, doing)
        } else {
            self.in_files(photos, &options)
        }
    }

    fn in_files(&self, photos: &[Photo], options: &Options) -> Result<Matched> {
        let mut walks = Vec::new();
        let mut tracks = Vec::new();
        for file in &self.tracks {
            let read = || -> Result<_> { Ok(trackfile::read(&fs::read(file)?)?) };
            let name = file.file_name().unwrap_or(file.as_os_str());
            for track in read().with_context(|| format!("{}", file.display()))? {
                let (Some((start, end)), Some(place)) = (track.span(), track.start()) else {
                    continue;
                };
                walks.push(Walk {
                    name: name.to_string_lossy().into_owned(),
                    start,
                    end,
                    offset: trackfile::offset(place, start),
                });
                tracks.push(Some(track));
            }
        }
        let outcome = matching::place(photos, &walks, options, |walk| {
            tracks[walk].take().context("a track was asked for twice")
        })?;
        Ok(Matched {
            outcome,
            walks,
            activities: Vec::new(),
        })
    }
}

fn on_strava(
    photos: &[Photo],
    options: &Options,
    listed: &mut Listed,
    doing: &mut dyn FnMut(Doing) -> ControlFlow<()>,
) -> Result<Matched> {
    const UNWANTED: &str = "nobody is waiting for it any more";
    let mut credentials = Credentials::required()?;
    let strava = Strava::new()?;
    if doing(Doing::Asking).is_break() {
        bail!(UNWANTED);
    }
    let (activities, walks) = match options.window(photos) {
        Some((after, before)) => {
            strava.renew(&mut credentials)?;
            match listed.between(after, before) {
                Some(known) => known,
                None => {
                    let walks = strava.walks(&credentials, after, before)?;
                    let found = walks.iter().cloned().unzip();
                    *listed = Listed(Some(List {
                        after,
                        before,
                        at: Instant::now(),
                        walks,
                    }));
                    found
                }
            }
        }
        None => Default::default(),
    };
    // Only a help: without it every walk is asked for.
    let cache = Cache::open().ok();
    let mut failures = 0;
    let outcome = matching::place(photos, &walks, options, |walk| {
        let (id, walk) = (activities[walk].id, &walks[walk]);
        if doing(Doing::Reading(walk)).is_break() {
            bail!(UNWANTED);
        }
        // One cropped on Strava since is another walk.
        let name = format!("{id}-{}-{}.json", walk.start, walk.end);
        if let Some(streams) = cache.as_ref().and_then(|cache| cache.get::<Streams>(&name)) {
            return Ok(streams.track(walk.start));
        }
        // Each is a request, and Strava allows a hundred a quarter of an hour.
        // Once it has stopped answering, asking on only uses up more.
        if failures >= PATIENCE {
            bail!("Strava stopped answering");
        }
        let streams = strava.streams(&credentials, id);
        failures += usize::from(streams.is_err());
        let streams = streams?;
        if let Some(cache) = &cache
            && streams.is_whole()
        {
            let _ = cache.put(&name, &streams);
        }
        Ok(streams.track(walk.start))
    })?;
    Ok(Matched {
        outcome,
        walks,
        activities,
    })
}

#[cfg(test)]
mod tests {
    use jiff::tz::Offset;

    use super::*;

    #[test]
    fn a_list_of_walks_answers_only_for_the_time_it_covers() {
        let walk = |start| {
            let activity = Activity {
                id: start as u64,
                metres: None,
                sport: None,
            };
            let walk = Walk {
                name: String::new(),
                start,
                end: start + 10,
                offset: Offset::UTC,
            };
            (activity, walk)
        };
        let list = |at| {
            Listed(Some(List {
                after: 0,
                before: 100,
                at,
                walks: vec![walk(20), walk(80)],
            }))
        };
        let listed = list(Instant::now());
        let ids = |after, before| {
            let (activities, _) = listed.between(after, before)?;
            Some(activities.iter().map(|a| a.id).collect::<Vec<_>>())
        };
        assert_eq!(ids(0, 100), Some(vec![20, 80]));
        assert_eq!(ids(50, 90), Some(vec![80]));
        assert_eq!(ids(50, 101), None);
        assert!(Listed::default().between(0, 1).is_none());
        if let Some(old) = Instant::now().checked_sub(FRESH) {
            assert!(list(old).between(0, 100).is_none());
        }
    }

    #[test]
    fn how_fast_a_clock_ran_is_said_in_seconds_or_in_words() {
        let seconds = |text| duration(text).map(|out| out.as_secs()).ok();
        for (text, out) in [
            ("4033", 4033),
            ("-90", -90),
            ("1h7m13s", 4033),
            ("-1h", -3600),
            ("2d", 172_800),
        ] {
            assert_eq!(seconds(text), Some(out), "{text}");
        }
        assert_eq!(seconds("an hour"), None);
        assert_eq!(seconds("1mo"), None);
    }
}
