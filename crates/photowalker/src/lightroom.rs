//! `photowalker match`: the plug-in's side of things. Lines and tabs go in and
//! out rather than JSON, because Lightroom's Lua has no JSON parser.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Write},
};

use anyhow::{Context, Result};
use jiff::tz::Offset;
use photowalker_core::{clock, matching::Photo, photo};
use rayon::prelude::*;

use crate::walks::Matching;

pub fn run(matching: &Matching) -> Result<()> {
    let lines: Vec<String> = io::stdin().lock().lines().collect::<Result<_, _>>()?;
    let read: Vec<_> = lines
        .par_iter()
        .map(|line| parse(line))
        .collect::<Result<_>>()?;
    let undated = read.iter().filter(|(_, photo)| photo.is_none()).count();
    let (ids, photos): (Vec<_>, Vec<_>) = read
        .into_iter()
        .filter_map(|(id, photo)| Some((id, photo?)))
        .unzip();
    let outcome = matching.place(&photos)?;

    let mut out = io::stdout().lock();
    for (photo, place) in &outcome.placed {
        let altitude = place
            .altitude
            .map(|a| format!("{a:.1}"))
            .unwrap_or_default();
        writeln!(
            out,
            "place\t{}\t{:.7}\t{:.7}\t{altitude}",
            ids[*photo], place.latitude, place.longitude
        )?;
    }
    for line in outcome.summary.lines() {
        writeln!(out, "say\t{}", line.replace('\t', " "))?;
    }
    if undated > 0 && !photos.is_empty() {
        writeln!(out, "say\t{undated} more had no capture time.")?;
    }
    Ok(())
}

/// `<id> TAB <capture time> TAB <file>`; None for the photo when the time is
/// missing.
fn parse(line: &str) -> Result<(&str, Option<Photo>)> {
    let mut fields = line.splitn(3, '\t');
    let (Some(id), Some(time)) = (fields.next(), fields.next()) else {
        return Err(anyhow::anyhow!("{line:?}")).context("not an id, a tab and a time");
    };
    let photo = clock::wall(time).map(|wall| Photo {
        wall,
        offset: fields.next().and_then(|file| offset(file, wall)),
    });
    Ok((id, photo))
}

/// The time zone the camera recorded, which Lightroom does not pass on. The
/// file may be on a disk that is not there, which only means not knowing. One
/// whose time was since changed in Lightroom no longer goes with its zone.
fn offset(file: &str, wall: jiff::civil::DateTime) -> Option<Offset> {
    let taken = photo::read(BufReader::new(File::open(file).ok()?)).ok()?;
    let same = taken.wall?.duration_until(wall).as_secs() == 0;
    taken.offset.filter(|_| same)
}
