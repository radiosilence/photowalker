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
        let (paths, mut failures) = files::find(&self.paths);
        let read: Vec<_> = paths.par_iter().map(|path| files::read(path)).collect();

        let mut photos = Vec::new();
        let (mut located, mut undated) = (0, 0);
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
        if photos.iter().any(|(_, photo)| !photo.settled) {
            let (paths, photos): (Vec<_>, Vec<_>) = photos.into_iter().unzip();
            let outcome = self.matching.place(&photos)?;
            println!("{}", outcome.summary);
            if !self.dry_run && !outcome.doubts.is_empty() {
                let doubts = outcome
                    .doubts
                    .iter()
                    .map(|[used, other]| format!("  {used}\n  {other}"));
                bail!(
                    "Nothing was written, since the clock can as well be read another way. Look at some photos with --dry-run, then say which it was:\n{}",
                    doubts.collect::<Vec<_>>().join(
                        "\nand for another camera, whose photos then need a run of their own:\n"
                    )
                );
            }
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
