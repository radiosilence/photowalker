//! `photowalker tag`: geotags photo files without Lightroom.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anstream::println;
use anyhow::{Result, bail};
use clap::Args;
use indicatif::{ParallelProgressIterator, ProgressBar};
use photowalker::{files, strava::ACTIVITY, walks::Matched};
use photowalker_core::{
    matching::{Doubt, Photo},
    photo::{Home, Taken},
};
use rayon::prelude::*;

use crate::{
    args::Walks,
    report::{self, DOUBT, KEPT, PLACED, QUIET, STRAVA, STRONG, WALK, WRONG, plain},
};

#[derive(Args)]
pub struct Tag {
    /// Photos, and folders to look for them in
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    #[command(flatten)]
    walks: Walks,
    /// Only photos by this camera, as when its clock differs from the others'
    #[arg(long, value_name = "MODEL")]
    camera: Option<String>,
    /// Also replace locations that photos already have
    #[arg(long)]
    replace: bool,
    /// Say where each photo would go and write nothing
    #[arg(long, short = 'n')]
    dry_run: bool,
}

impl Tag {
    pub fn run(&self) -> Result<()> {
        let looking = report::working("Looking for photos");
        let (paths, mut failures) = files::find(&self.paths);
        drop(looking);
        let read: Vec<_> = paths
            .par_iter()
            .progress_with(report::counting("Reading photos", paths.len()))
            .map(|path| files::read(path))
            .collect();

        let mut photos = Vec::new();
        let (mut located, mut undated, mut skipped, mut failed) = (0, 0, 0, 0);
        let mut others = BTreeSet::new();
        for (path, taken) in paths.iter().zip(read) {
            let Taken {
                wall,
                offset,
                camera,
                located: settled,
                place: _,
            } = match taken {
                Ok(taken) => taken,
                Err(error) => {
                    failures.push(format!("{}: {error:#}", path.display()));
                    failed += 1;
                    continue;
                }
            };
            if let Some(wanted) = &self.camera
                && !camera
                    .as_deref()
                    .unwrap_or_default()
                    .eq_ignore_ascii_case(wanted)
            {
                skipped += 1;
                others.insert(camera.unwrap_or("a camera without a name".into()));
                continue;
            }
            let settled = settled && !self.replace;
            located += usize::from(settled);
            match wall {
                Some(wall) => {
                    let photo = Photo {
                        wall,
                        offset,
                        camera,
                        settled,
                    };
                    photos.push((path, photo));
                }
                None => undated += usize::from(!settled),
            }
        }
        let mut problems = Vec::new();
        if let Some(wanted) = &self.camera
            && photos.is_empty()
            && located + undated == 0
            && !others.is_empty()
        {
            let others: Vec<_> = others.into_iter().collect();
            problems.push(format!(
                "No photo there is by {wanted}. They are by {}.",
                others.join(", ")
            ));
        }
        let wanted = photos.iter().filter(|(_, photo)| !photo.settled).count();
        let (mut inside, mut beside, mut doubted) = (0, 0, 0);
        let (mut away, mut unread) = (0, 0);
        let mut notes = Vec::new();
        if wanted > 0 {
            let (files, photos): (Vec<_>, Vec<_>) = photos.into_iter().unzip();
            let matched = self.walks.place(&photos)?;
            let outcome = &matched.outcome;
            let several = photos.iter().any(|photo| photo.camera != photos[0].camera);
            for doubt in &outcome.doubts {
                let about = about(doubt, several);
                if self.dry_run {
                    notes.push((DOUBT, about));
                } else {
                    problems.push(about);
                }
            }
            let progress = if self.dry_run {
                ProgressBar::hidden()
            } else {
                report::counting("Writing locations", outcome.placed.len())
            };
            let fates: Vec<Fate> = outcome
                .placed
                .par_iter()
                .progress_with(progress)
                .map(|placed| {
                    let in_doubt = |doubt: &Doubt| doubt.photos.contains(&placed.photo);
                    if outcome.doubts.iter().any(in_doubt) {
                        Fate::Doubted
                    } else if self.dry_run {
                        Fate::Placed
                    } else {
                        match files::write(files[placed.photo], placed.place) {
                            Ok(()) => Fate::Placed,
                            Err(error) => Fate::Failed(format!("{error:#}")),
                        }
                    }
                })
                .collect();
            for (placed, fate) in outcome.placed.iter().zip(&fates) {
                let path = files[placed.photo];
                match fate {
                    Fate::Placed if files::home(path) == Some(Home::Sidecar) => beside += 1,
                    Fate::Placed => inside += 1,
                    Fate::Doubted => doubted += 1,
                    Fate::Failed(error) => {
                        failures.push(format!("{}: {error}", path.display()));
                        failed += 1;
                    }
                }
            }
            unread = outcome.unread.len();
            away = wanted - outcome.placed.len() - unread;
            if outcome.placed.is_empty() {
                println!("{}\n", plain_lines(&outcome.found));
            } else {
                list(&matched, &files, &fates);
            }
            notes.splice(0..0, outcome.notes.iter().map(|note| (QUIET, plain(note))));
        }
        if !paths.is_empty() {
            let total = paths.len();
            println!("{STRONG}{total} photo{}{STRONG:#}", plural(total));
        }
        let placed = if self.dry_run {
            "would be placed"
        } else {
            "placed"
        };
        for (style, count, what) in [
            (PLACED, inside, format!("{placed}, in the file itself")),
            (
                PLACED,
                beside,
                format!("{placed}, in an .xmp file beside the raw"),
            ),
            (
                DOUBT,
                doubted,
                "left alone, since the clock is in doubt".into(),
            ),
            (
                KEPT,
                located,
                "already had a location and left alone; --replace changes that".into(),
            ),
            (QUIET, away, "taken where no walk was being recorded".into()),
            (DOUBT, unread, "on a walk that could not be read".into()),
            (QUIET, undated, "without a capture time".into()),
            (QUIET, skipped, "by another camera".into()),
            (WRONG, failed, "failed".into()),
        ] {
            if count > 0 {
                println!("{style}{count:>5}{style:#}  {what}");
            }
        }
        if self.dry_run {
            notes.push((QUIET, "This was a dry run, so nothing was written.".into()));
        }
        if !notes.is_empty() {
            println!();
        }
        for (style, note) in notes {
            println!("{style}{note}{style:#}");
        }
        if paths.is_empty() {
            println!("No photos there.");
        }
        if !failures.is_empty() {
            problems.push(format!(
                "{} failed:\n{}",
                failures.len(),
                failures.join("\n")
            ));
        }
        if !problems.is_empty() {
            bail!(problems.join("\n"));
        }
        Ok(())
    }
}

/// What became of a photo that was on a walk.
enum Fate {
    Placed,
    Doubted,
    Failed(String),
}

/// Each walk, and the photos on it in the order they were taken.
fn list(matched: &Matched, files: &[&PathBuf], fates: &[Fate]) {
    let Matched {
        outcome,
        walks,
        activities,
    } = matched;
    let placed = || outcome.placed.iter().zip(fates);
    let folder = shared(placed().map(|(placed, _)| files[placed.photo].as_path()));
    let name = |photo: usize| {
        let path = files[photo];
        let short = folder.and_then(|folder| path.strip_prefix(folder).ok());
        plain(&short.unwrap_or(path).to_string_lossy())
    };
    for (index, walk) in walks.iter().enumerate() {
        let mut on: Vec<_> = placed().filter(|(p, _)| p.walk == index).collect();
        if on.is_empty() {
            continue;
        }
        on.sort_by_key(|(placed, _)| placed.at);
        println!("{WALK}{}{WALK:#}, {}", plain(&walk.name), walk.when());
        if let Some(activity) = activities.get(index) {
            println!(
                "View on Strava: {STRAVA}{ACTIVITY}{}{STRAVA:#}",
                activity.id
            );
        }
        let names: Vec<_> = on.iter().map(|(placed, _)| name(placed.photo)).collect();
        let width = names.iter().map(|name| name.chars().count()).max();
        for ((placed, fate), name) in on.iter().zip(&names) {
            let photo = report::photo(name, files[placed.photo], width.unwrap_or_default());
            let time = walk.local(placed.at, "%H:%M:%S");
            let time = format!("{QUIET}{time}{QUIET:#}");
            let place = report::place(placed.place);
            let fate = match fate {
                Fate::Placed => String::new(),
                Fate::Doubted => format!("  {DOUBT}clock in doubt{DOUBT:#}"),
                Fate::Failed(_) => format!("  {WRONG}failed{WRONG:#}"),
            };
            println!("  {photo}  {time}  {place}{fate}");
        }
        if let Some(settled) = outcome.settled.get(&index) {
            let settled = settled.len();
            println!("  {KEPT}and {settled} that already had a location{KEPT:#}");
        }
        println!();
    }
}

/// The deepest folder that all the photos are in, which their names can go
/// without.
fn shared<'a>(mut photos: impl Iterator<Item = &'a Path> + Clone) -> Option<&'a Path> {
    let rest = photos.clone();
    let mut folders = photos.next()?.parent()?.ancestors();
    folders.find(|folder| rest.clone().all(|photo| photo.starts_with(folder)))
}

fn plain_lines(text: &str) -> String {
    text.lines().map(plain).collect::<Vec<_>>().join("\n")
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// `several`: there are other cameras, which the options must leave alone.
fn about(doubt: &Doubt, several: bool) -> String {
    let count = doubt.photos.len();
    let camera = doubt.camera.as_deref().unwrap_or_default();
    let only = if several {
        format!("--camera {} ", quoted(camera))
    } else {
        String::new()
    };
    let options = doubt.ways.iter().map(|way| way.said(doubt.fast_ms));
    let options: String = options.map(|way| format!("\n  {only}{way}")).collect();
    format!(
        "{count} {} left alone, since the clock of {} is in doubt. It may have been {}, or something else that --clock and --fast can say. Look at the places with --dry-run first:{options}",
        if count == 1 { "photo is" } else { "photos are" },
        if camera.is_empty() {
            "the camera"
        } else {
            camera
        },
        if doubt.ways.len() == 1 {
            "this"
        } else {
            "one of these"
        },
    )
}

/// As a shell takes it. The name comes from the photo, so it could hold
/// anything.
fn quoted(name: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if !name.is_empty() && !name.starts_with('-') && name.chars().all(plain) {
        return name.into();
    }
    format!("'{}'", name.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cameras_name_is_safe_to_paste_into_a_shell() {
        for (name, safe) in [
            ("X-T4", "X-T4"),
            ("Canon EOS 40D", "'Canon EOS 40D'"),
            ("a'; rm b", r"'a'\''; rm b'"),
            ("", "''"),
        ] {
            assert_eq!(quoted(name), safe);
        }
    }
}
