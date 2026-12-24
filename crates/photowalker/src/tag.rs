//! `photowalker tag`: geotags photo files without Lightroom.

use std::{collections::BTreeSet, path::PathBuf};

use anyhow::{Result, bail};
use clap::Args;
use photowalker_core::{
    matching::{Doubt, Photo},
    photo::Taken,
};
use rayon::prelude::*;

use crate::{files, walks::Matching};

#[derive(Args)]
pub struct Tag {
    /// Photos, and folders to look for them in
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    #[command(flatten)]
    matching: Matching,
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
        let (paths, mut failures) = files::find(&self.paths);
        let read: Vec<_> = paths.par_iter().map(|path| files::read(path)).collect();

        let mut photos = Vec::new();
        let (mut located, mut undated) = (0, 0);
        let mut others = BTreeSet::new();
        for (path, taken) in paths.iter().zip(read) {
            let Taken {
                wall,
                offset,
                camera,
                located: settled,
            } = match taken {
                Ok(taken) => taken,
                Err(error) => {
                    failures.push(format!("{}: {error:#}", path.display()));
                    continue;
                }
            };
            if let Some(wanted) = &self.camera
                && !camera
                    .as_deref()
                    .unwrap_or_default()
                    .eq_ignore_ascii_case(wanted)
            {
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
        if photos.iter().any(|(_, photo)| !photo.settled) {
            let (paths, photos): (Vec<_>, Vec<_>) = photos.into_iter().unzip();
            let outcome = self.matching.place(&photos)?;
            println!("{}", outcome.summary);
            let several = photos.iter().any(|photo| photo.camera != photos[0].camera);
            for doubt in &outcome.doubts {
                let about = about(doubt, several);
                if self.dry_run {
                    println!("{about}");
                } else {
                    problems.push(about);
                }
            }
            if self.dry_run {
                for (photo, place) in &outcome.placed {
                    let path = paths[*photo].display();
                    println!("{path}\t{:.7}\t{:.7}", place.latitude, place.longitude);
                }
            } else {
                let held = |photo| {
                    outcome
                        .doubts
                        .iter()
                        .any(|doubt| doubt.photos.contains(photo))
                };
                let written: Vec<_> = outcome
                    .placed
                    .par_iter()
                    .filter(|(photo, _)| !held(photo))
                    .map(|(photo, place)| (paths[*photo], files::write(paths[*photo], *place)))
                    .collect();
                for (path, written) in written {
                    if let Err(error) = written {
                        failures.push(format!("{}: {error:#}", path.display()));
                    }
                }
            }
        }
        for (count, what) in [
            (
                located,
                "already had a location and were left alone; --replace changes them",
            ),
            (undated, "had no capture time"),
        ] {
            if count > 0 {
                println!("{count} {what}.");
            }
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

/// `several`: there are other cameras, which the options must leave alone.
fn about(doubt: &Doubt, several: bool) -> String {
    let count = doubt.photos.len();
    let camera = doubt.camera.as_deref().unwrap_or_default();
    let only = if several {
        format!("--camera {} ", quoted(camera))
    } else {
        String::new()
    };
    let options = doubt.options.iter();
    let options: String = options.map(|way| format!("\n  {only}{way}")).collect();
    format!(
        "{count} {} left alone, since the clock of {} is in doubt. It may have been {}, or something else that --clock and --fast can say. Look at the places with --dry-run first:{options}",
        if count == 1 { "photo is" } else { "photos are" },
        if camera.is_empty() {
            "the camera"
        } else {
            camera
        },
        if doubt.options.len() == 1 {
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
