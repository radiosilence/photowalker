//! What the app remembers between runs, in `app.json` beside the sign-in.

use std::{fs, io::Write, path::PathBuf};

use anyhow::Result;
use jiff::tz::TimeZone;
use koan_kit::{app::*, update::Channel};
use photowalker::credentials;
use serde::{Deserialize, Serialize};

/// Folders offered again on the first page.
const RECENT: usize = 6;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Prefs {
    /// The setup has been gone through, so nothing it asks about is news.
    pub welcomed: bool,
    /// Whether maps may be fetched from OpenStreetMap.
    pub maps: bool,
    /// Home's time zone, where the user has said.
    pub home: Option<String>,
    pub recent: Vec<PathBuf>,
    /// Whether to look for new versions.
    pub updates: bool,
    /// Whether to take builds from main; None is as this build was.
    pub main: Option<bool>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            welcomed: false,
            maps: false,
            home: None,
            recent: Vec::new(),
            updates: true,
            main: None,
        }
    }
}

impl Global for Prefs {}

impl Prefs {
    /// What was saved. A file that cannot be read is as good as none.
    pub fn load() -> Self {
        let read = || -> Result<Self> { Ok(serde_json::from_slice(&fs::read(file()?)?)?) };
        read().unwrap_or_default()
    }

    /// Changes them, on the disk too, and draws every window again.
    pub fn change(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let prefs = cx.global_mut::<Self>();
        let before = prefs.clone();
        change(prefs);
        if *prefs == before {
            return;
        }
        if let Err(error) = prefs.save() {
            eprintln!("the app's settings could not be saved: {error:#}");
        }
        cx.refresh_windows();
    }

    fn save(&self) -> Result<()> {
        let file = file()?;
        let folder = file.parent().unwrap_or(&file);
        fs::create_dir_all(folder)?;
        let mut draft = tempfile::NamedTempFile::new_in(folder)?;
        draft.write_all(&serde_json::to_vec_pretty(self)?)?;
        draft.persist(&file)?;
        Ok(())
    }

    /// None is where photowalker would take home to be.
    pub fn home(&self) -> Option<TimeZone> {
        TimeZone::get(self.home.as_deref()?).ok()
    }

    pub fn opened(&mut self, folder: PathBuf) {
        self.recent.retain(|known| *known != folder);
        self.recent.insert(0, folder);
        self.recent.truncate(RECENT);
    }

    pub fn updating(&self) -> koan_kit::update::Prefs {
        koan_kit::update::Prefs {
            auto: self.updates,
            channel: self
                .main
                .map(|main| if main { Channel::Main } else { Channel::Stable }),
        }
    }
}

fn file() -> Result<PathBuf> {
    Ok(credentials::directory()?.join("app.json"))
}

/// Where the app keeps what it can fetch again. Apart from the walks', whose
/// folder is emptied as Strava asks.
pub fn cache() -> PathBuf {
    if let Some(directory) = std::env::var_os("PHOTOWALKER_DIR") {
        return PathBuf::from(directory).join("app");
    }
    std::env::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".cache/photowalker-app")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_opened_again_moves_to_the_front_and_old_ones_go() {
        let mut prefs = Prefs::default();
        for name in ["a", "b", "c", "d", "e", "f", "g", "c"] {
            prefs.opened(name.into());
        }
        let expected = ["c", "g", "f", "e", "d", "b"].map(PathBuf::from);
        assert_eq!(prefs.recent, expected);
    }

    #[test]
    fn a_setting_added_since_the_file_was_written_has_its_default() {
        let prefs: Prefs = serde_json::from_str(r#"{"welcomed": true}"#).expect("prefs");
        assert!(prefs.welcomed && prefs.updates && !prefs.maps);
    }
}
