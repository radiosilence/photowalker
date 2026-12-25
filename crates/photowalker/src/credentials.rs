//! The sign-in, and the user's own Strava app if they use one, kept in one file only its owner can read.
//! Nothing here derives `Debug`, so none of it can reach a log or an error.

use std::{fs, io, path::PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// A Strava app of the user's own. Without one the sign-in is through
/// photowalker's, whose secret only its service holds.
#[derive(Serialize, Deserialize)]
pub struct App {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
    pub expires_at: i64,
}

#[derive(Serialize, Deserialize)]
pub struct Credentials {
    pub app: Option<App>,
    pub tokens: Tokens,
    pub name: Option<String>,
    /// The computer's time zone at the first sign-in, taken as home's: a
    /// laptop abroad has usually moved to local time, and the camera may not.
    #[serde(default)]
    pub home: Option<String>,
}

/// There is no sign-in. What to do about it is for each front end to say.
#[derive(Debug)]
pub struct NotConnected;

impl std::fmt::Display for NotConnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Strava is not connected")
    }
}

impl std::error::Error for NotConnected {}

/// Where photowalker keeps what it is told.
pub fn directory() -> Result<PathBuf> {
    if let Some(directory) = std::env::var_os("PHOTOWALKER_DIR") {
        return Ok(directory.into());
    }
    let home = std::env::home_dir().context("no home directory")?;
    Ok(home.join(".config/photowalker"))
}

fn file() -> Result<PathBuf> {
    Ok(directory()?.join("credentials.json"))
}

impl Credentials {
    pub fn load() -> Result<Option<Self>> {
        let file = file()?;
        match fs::read(&file) {
            Ok(text) => Ok(Some(serde_json::from_slice(&text).with_context(|| {
                format!("{} is damaged; connect again", file.display())
            })?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("reading {}", file.display())),
        }
    }

    pub fn required() -> Result<Self> {
        Ok(Self::load()?.ok_or(NotConnected)?)
    }

    /// Replaces the file whole, so a crash leaves the old one or the new one.
    /// A temporary file is created readable by its owner alone.
    pub fn save(&self) -> Result<()> {
        let directory = directory()?;
        fs::create_dir_all(&directory)
            .with_context(|| format!("creating {}", directory.display()))?;
        let mut draft = tempfile::NamedTempFile::new_in(&directory)?;
        serde_json::to_writer(&mut draft, self)?;
        draft.as_file().sync_all()?;
        draft.persist(file()?)?;
        Ok(())
    }

    pub fn forget() -> Result<()> {
        match fs::remove_file(file()?) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}
