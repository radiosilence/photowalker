//! Where walks come from: track files when any are named, and Strava when not.
//! Both front ends, the terminal and the plug-in, place photos through here.

use std::{fs, path::PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args;
use jiff::{SignedDuration, Span, SpanRelativeTo, tz::TimeZone};
use photowalker_core::{
    clock::{Clock, UnknownClock},
    matching::{self, Options, Outcome, Photo, Walk},
    trackfile,
};

use crate::{
    cache::Cache,
    credentials::Credentials,
    report,
    strava::{Strava, Streams},
};

/// How many walks may fail to download before the rest are not asked for.
const PATIENCE: usize = 3;

/// What both commands that place photos can be told.
#[derive(Args)]
pub struct Matching {
    /// A GPX, TCX or FIT file to use instead of Strava; can be repeated
    #[arg(long = "track", value_name = "FILE")]
    tracks: Vec<PathBuf>,
    /// What the camera's clock was set to: auto, camera (the time zone each
    /// photo records), walk (the walk's local time), home (home's time zone),
    /// a time zone such as Africa/Cairo or an offset such as +02:00
    #[arg(long, default_value = "auto", allow_hyphen_values = true, value_parser = clock)]
    clock: Setting,
    /// How fast the camera's clock ran, such as 1h or 2m30s, or in seconds;
    /// negative for slow
    #[arg(long, default_value = "0", allow_hyphen_values = true, value_parser = duration)]
    fast: SignedDuration,
    /// Home's time zone, such as Europe/London [default: this computer's when
    /// Strava was first connected, or else now]
    #[arg(long, value_name = "ZONE", value_parser = zone)]
    home: Option<TimeZone>,
    /// How many seconds from a recorded point a photo may be
    #[arg(long, default_value_t = 300)]
    slack: u32,
}

/// None is auto. Named, because clap would read an `Option` as a flag that
/// may be left out.
#[derive(Clone)]
struct Setting(Option<Clock>);

fn clock(text: &str) -> Result<Setting, UnknownClock> {
    Clock::parse(text).map(Setting)
}

fn duration(text: &str) -> Result<SignedDuration, jiff::Error> {
    match text.parse() {
        Ok(seconds) => Ok(SignedDuration::from_secs(seconds)),
        // A clock that lost its date can be days out.
        Err(_) => text
            .parse::<Span>()?
            .to_duration(SpanRelativeTo::days_are_24_hours()),
    }
}

fn zone(name: &str) -> Result<TimeZone, jiff::Error> {
    TimeZone::get(name)
}

/// A sign-in that cannot be read is no reason to fail when files are used.
fn saved_home() -> Option<TimeZone> {
    TimeZone::get(&Credentials::load().ok()??.home?).ok()
}

/// What came of looking for photos on walks.
pub struct Matched {
    pub outcome: Outcome,
    pub walks: Vec<Walk>,
    /// Each walk's id on Strava; empty when they came from files.
    pub activities: Vec<u64>,
}

impl Matching {
    pub fn place(&self, photos: &[Photo]) -> Result<Matched> {
        let options = Options {
            clock: self.clock.0.clone(),
            fast_ms: i64::try_from(self.fast.as_millis())?,
            slack_ms: i64::from(self.slack) * 1000,
            home: self
                .home
                .clone()
                .or_else(saved_home)
                .unwrap_or_else(TimeZone::system),
        };
        if self.tracks.is_empty() {
            on_strava(photos, &options)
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

fn on_strava(photos: &[Photo], options: &Options) -> Result<Matched> {
    let mut credentials = Credentials::required()?;
    let strava = Strava::new()?;
    let progress = report::working("Asking Strava for walks");
    let (activities, walks): (Vec<_>, Vec<_>) = match options.window(photos) {
        Some((after, before)) => {
            strava.renew(&mut credentials)?;
            strava
                .walks(&credentials, after, before)?
                .into_iter()
                .unzip()
        }
        None => Default::default(),
    };
    // Only a help: without it every walk is asked for.
    let cache = Cache::open().ok();
    let mut failures = 0;
    let outcome = matching::place(photos, &walks, options, |walk| {
        let (id, walk) = (activities[walk], &walks[walk]);
        progress.set_message(format!(
            "Reading {}, {}",
            report::plain(&walk.name),
            walk.when()
        ));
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
    use super::*;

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
