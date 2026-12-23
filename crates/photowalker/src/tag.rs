//! `photowalker tag`: geotags photo files without Lightroom.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Args;
use photowalker_core::{matching::Photo, photo::Taken};
use rayon::prelude::*;

use crate::{files, walks::Matching};

#[derive(Args)]
pub struct Tag {
    /// Photos, and folders to look for them in
    #[arg(required = true)]
    paths: Vec<PathBuf>,
    #[command(flatten)]
    matching: Matching,
    /// Also replace locations that photos already have
    #[arg(long)]
    replace: bool,
    /// Say where each photo would go and write nothing
    #[arg(long, short = 'n')]
    dry_run: bool,
}

impl Tag {
    pub fn run(&self) -> Result<()> {
        let paths = files::find(&self.paths)?;
        let read: Vec<_> = paths.par_iter().map(|path| files::read(path)).collect();

        let mut failures = Vec::new();
        let mut photos = Vec::new();
        let (mut located, mut undated) = (0, 0);
        for (path, taken) in paths.iter().zip(read) {
            match taken {
                Err(error) => failures.push(format!("{}: {error:#}", path.display())),
                Ok(Taken { located: true, .. }) if !self.replace => located += 1,
                Ok(Taken { wall: None, .. }) => undated += 1,
                Ok(Taken {
                    wall: Some(wall),
                    offset,
                    ..
                }) => {
                    photos.push((path, Photo { wall, offset }));
                }
            }
        }
        if !photos.is_empty() {
            let (paths, photos): (Vec<_>, Vec<_>) = photos.into_iter().unzip();
            let outcome = self.matching.place(&photos)?;
            println!("{}", outcome.summary);
            if self.dry_run {
                for (photo, place) in &outcome.placed {
                    let path = paths[*photo].display();
                    println!("{path}\t{:.7}\t{:.7}", place.latitude, place.longitude);
                }
            } else {
                let written: Vec<_> = outcome
                    .placed
                    .par_iter()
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
            bail!("{} failed:\n{}", failures.len(), failures.join("\n"));
        }
        Ok(())
    }
}
