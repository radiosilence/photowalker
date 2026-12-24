//! Walks already read from Strava. Each costs a request, and Strava allows its
//! app a hundred a quarter of an hour, so a dry run followed by a real one, or
//! a run that used up the limit followed by another, asks for none twice.

use std::{
    fs, io,
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};

/// The longest Strava lets its data be kept:
/// <https://www.strava.com/legal/api_policy>.
const LIFE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub struct Cache(PathBuf);

impl Cache {
    fn directory() -> Result<PathBuf> {
        if let Some(directory) = std::env::var_os("PHOTOWALKER_DIR") {
            return Ok(PathBuf::from(directory).join("cache"));
        }
        let home = std::env::home_dir().context("no home directory")?;
        Ok(home.join(".cache/photowalker"))
    }

    /// Deletes what is too old to keep, wanted or not.
    pub fn open() -> Result<Self> {
        let directory = Self::directory()?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let age = SystemTime::now().duration_since(entry.metadata()?.modified()?);
            if age.is_err() || age.is_ok_and(|age| age >= LIFE) {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(Self(directory))
    }

    pub fn get<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_slice(&fs::read(self.0.join(name)).ok()?).ok()
    }

    /// Whole or not at all, and like any temporary file readable by its owner
    /// alone: a walk can start at home.
    pub fn put(&self, name: &str, walk: &impl Serialize) -> Result<()> {
        let mut draft = tempfile::NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(&mut draft, walk)?;
        draft.persist(self.0.join(name))?;
        Ok(())
    }

    pub fn forget() -> Result<()> {
        match fs::remove_dir_all(Self::directory()?) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}
