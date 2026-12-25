//! The disks and cards this computer has mounted, and word of when that
//! changes.

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use futures::{StreamExt, channel::mpsc};
use koan_kit::app::*;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::work::off;

/// Mounting makes a folder first and fills it after.
const SETTLE: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    pub name: SharedString,
    pub path: PathBuf,
    /// It has the folder every camera keeps its photos in.
    pub camera: bool,
}

#[derive(Default)]
pub struct Volumes {
    pub found: Vec<Volume>,
    watcher: Option<RecommendedWatcher>,
    watched: BTreeSet<PathBuf>,
    looking: Option<Task<()>>,
    watching: Option<Task<()>>,
}

impl Volumes {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut volumes = Self::default();
        volumes.look(cx);
        volumes.watch(cx);
        volumes
    }

    /// Off the main thread: a network disk that has gone can take a while to
    /// say so.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.looking = Some(cx.spawn(async move |this, cx| {
            for wait in [None, Some(SETTLE)] {
                if let Some(wait) = wait {
                    cx.background_executor().timer(wait).await;
                }
                let found = off(|| list(&parents(), &hidden()))
                    .await
                    .unwrap_or_default();
                let told = this.update(cx, |this, cx| {
                    this.keep_watch();
                    if this.found != found {
                        this.found = found;
                        cx.notify();
                    }
                });
                if told.is_err() {
                    return;
                }
            }
        }));
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let (tell, mut told) = mpsc::unbounded();
        // Without it the list is as it was when the app opened.
        self.watcher = watcher(move || drop(tell.unbounded_send(()))).ok();
        self.keep_watch();
        self.watching = Some(cx.spawn(async move |this, cx| {
            while told.next().await.is_some() {
                // One disk is several events.
                while told.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.look(cx)).is_err() {
                    return;
                }
            }
        }));
    }
}

impl Volumes {
    /// Watches the folders disks are mounted in. Linux makes the user's own for
    /// the first disk, so until then it is the nearest above that is watched.
    fn keep_watch(&mut self) {
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        let there = |parent: PathBuf| {
            let found = parent.ancestors().find(|folder| folder.is_dir())?;
            (found != Path::new("/")).then(|| found.to_owned())
        };
        let wanted: BTreeSet<_> = parents().into_iter().filter_map(there).collect();
        // One that went took its watch with it.
        for gone in self.watched.difference(&wanted) {
            let _ = watcher.unwatch(gone);
        }
        self.watched.retain(|folder| wanted.contains(folder));
        for folder in wanted {
            let watching = self.watched.contains(&folder)
                || watcher.watch(&folder, RecursiveMode::NonRecursive).is_ok();
            if watching {
                self.watched.insert(folder);
            }
        }
    }
}

/// Tells of changes to what it is given to watch. Linux tells of a folder being
/// read too, which the list of disks does each time it is made.
fn watcher(mut changed: impl FnMut() + Send + 'static) -> notify::Result<RecommendedWatcher> {
    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| !event.kind.is_access()) {
            changed();
        }
    })
}

/// The folders disks are mounted in. A test's screenshots name their own.
fn parents() -> Vec<PathBuf> {
    if let Some(folder) = std::env::var_os("PHOTOWALKER_VOLUMES") {
        return vec![folder.into()];
    }
    if cfg!(target_os = "macos") {
        return vec!["/Volumes".into()];
    }
    if cfg!(target_os = "ios") {
        return Vec::new();
    }
    let user = std::env::var_os("USER").unwrap_or_default();
    ["/run/media", "/media"]
        .map(|folder| Path::new(folder).join(&user))
        .into()
}

/// What `mount` lists on macOS, where the system mounts disks of its own among
/// the user's and marks them for the Finder to leave out.
fn hidden() -> String {
    if !cfg!(target_os = "macos") {
        return String::new();
    }
    let listed = std::process::Command::new("/sbin/mount").output();
    listed
        .map(|said| String::from_utf8_lossy(&said.stdout).into_owned())
        .unwrap_or_default()
}

fn list(parents: &[PathBuf], mounts: &str) -> Vec<Volume> {
    let unseen: Vec<_> = mounts
        .lines()
        .filter_map(|line| line.split_once(" on ")?.1.rsplit_once(" ("))
        .filter(|(_, how)| how.contains("nobrowse"))
        .map(|(path, _)| Path::new(path))
        .collect();
    let entries = parents
        .iter()
        .filter_map(|parent| fs::read_dir(parent).ok());
    let mut found: Vec<Volume> = entries
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let (name, path) = (entry.file_name(), entry.path());
            // macOS lists the disk it started from as a link to `/`.
            let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let seen = !name.as_encoded_bytes().starts_with(b".") && !unseen.contains(&&*path);
            (folder && seen).then(|| Volume {
                name: name.to_string_lossy().into_owned().into(),
                camera: path.join("DCIM").is_dir(),
                path,
            })
        })
        .collect();
    found.sort_by_key(|volume| (!volume.camera, volume.name.to_lowercase()));
    found
}

/// What to call a folder: a card by its own name rather than its `DCIM`.
pub fn title(path: &Path) -> String {
    let own = |path: &Path| Some(path.file_name()?.to_string_lossy().into_owned());
    let dcim = path.file_name() == Some(OsStr::new("DCIM"));
    let named = path.parent().filter(|_| dcim).and_then(own);
    named
        .or_else(|| own(path))
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_come_before_other_disks_and_what_is_no_disk_is_left_out() {
        let folder = tempfile::tempdir().expect("folder");
        for path in ["backup", "X-T4/DCIM", ".hidden/DCIM", "Recovery"] {
            fs::create_dir_all(folder.path().join(path)).expect("made");
        }
        fs::write(folder.path().join("file"), "").expect("file");
        std::os::unix::fs::symlink("/", folder.path().join("Macintosh HD")).expect("link");
        let mounts = format!(
            "/dev/disk3s5 on {0}/Recovery (apfs, local, nobrowse)\n/dev/disk8s1 on {0}/X-T4 (exfat, local)\n",
            folder.path().display()
        );
        let found = list(&[folder.path().into(), "/nowhere/at/all".into()], &mounts);
        let found: Vec<_> = found.iter().map(|v| (v.name.as_ref(), v.camera)).collect();
        assert_eq!(found, [("X-T4", true), ("backup", false)]);
    }

    /// Linux alone, whose watcher tells of folders being read.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_that_is_only_read_has_not_changed() {
        let folder = tempfile::tempdir().expect("folder");
        let (tell, told) = std::sync::mpsc::channel();
        let changed = move || {
            let _ = tell.send(());
        };
        let mut watcher = watcher(changed).expect("a watcher");
        watcher
            .watch(folder.path(), RecursiveMode::NonRecursive)
            .expect("watched");
        list(&[folder.path().into()], "");
        assert!(told.recv_timeout(Duration::from_millis(500)).is_err());
        fs::create_dir(folder.path().join("X-T4")).expect("a card");
        assert!(told.recv_timeout(Duration::from_secs(10)).is_ok());
    }

    #[test]
    fn a_card_is_called_by_its_own_name() {
        assert_eq!(title(Path::new("/Volumes/X-T4/DCIM")), "X-T4");
        assert_eq!(title(Path::new("/Users/a/Pictures/Cairo")), "Cairo");
        assert_eq!(title(Path::new("/")), "/");
    }
}
