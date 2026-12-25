//! What both commands that place photos can be told, and what they show while
//! they do.

use std::{ops::ControlFlow, path::PathBuf};

use anyhow::Result;
use clap::Args;
use jiff::{SignedDuration, tz::TimeZone};
use photowalker::walks::{Doing, Listed, Matched, Matching, SLACK, duration};
use photowalker_core::{
    clock::{Clock, UnknownClock},
    matching::{Photo, Setting},
};

use crate::report;

#[derive(Args)]
pub struct Walks {
    /// A GPX, TCX or FIT file to use instead of Strava; can be repeated
    #[arg(long = "track", value_name = "FILE")]
    tracks: Vec<PathBuf>,
    /// What the camera's clock was set to: auto, camera (the time zone each
    /// photo records), walk (the walk's local time), home (home's time zone),
    /// a time zone such as Africa/Cairo or an offset such as +02:00
    #[arg(long, default_value = "auto", allow_hyphen_values = true, value_parser = clock)]
    clock: Said,
    /// How fast the camera's clock ran, such as 1h or 2m30s, or in seconds;
    /// negative for slow
    #[arg(long, default_value = "0", allow_hyphen_values = true, value_parser = duration)]
    fast: SignedDuration,
    /// Home's time zone, such as Europe/London [default: this computer's when
    /// Strava was first connected, or else now]
    #[arg(long, value_name = "ZONE", value_parser = zone)]
    home: Option<TimeZone>,
    /// How many seconds from a recorded point a photo may be
    #[arg(long, default_value_t = SLACK)]
    slack: u32,
}

/// None is auto. Named, because clap would read an `Option` as a flag that
/// may be left out.
#[derive(Clone)]
struct Said(Option<Clock>);

fn clock(text: &str) -> Result<Said, UnknownClock> {
    Clock::parse(text).map(Said)
}

fn zone(name: &str) -> Result<TimeZone, jiff::Error> {
    TimeZone::get(name)
}

impl Walks {
    pub fn place(&self, photos: &[Photo]) -> Result<Matched> {
        let matching = Matching {
            tracks: self.tracks.clone(),
            setting: Setting {
                clock: self.clock.0.clone(),
                fast_ms: i64::try_from(self.fast.as_millis())?,
            },
            home: self.home.clone(),
            slack: self.slack,
            ..Matching::default()
        };
        let mut progress = None;
        matching.place(photos, &mut Listed::default(), &mut |doing| {
            let progress =
                progress.get_or_insert_with(|| report::working("Asking Strava for walks"));
            if let Doing::Reading(walk) = doing {
                progress.set_message(format!(
                    "Reading {}, {}",
                    report::plain(&walk.name),
                    walk.when()
                ));
            }
            ControlFlow::Continue(())
        })
    }
}
