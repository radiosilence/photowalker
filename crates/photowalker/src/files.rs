//! Photos as files: finding them, reading when they were taken, and writing
//! where. Nothing that goes wrong half way can leave a photo or a sidecar
//! damaged: one is replaced whole, or added to where nothing points yet.

use std::{
    fs::{self, File, Metadata},
    io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom, Write},
    ops::Range,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use jiff::civil::DateTime;
use photowalker_core::{
    photo::{self, Change, Home, Taken, sidecar},
    track::Place,
};
use tempfile::NamedTempFile;

pub fn home(photo: &Path) -> Option<Home> {
    photo::home(photo.extension()?.to_str()?)
}

/// Folders that macOS shows as one file, whose photos belong to an app that
/// keeps track of them: Photos' library, Lightroom's previews.
const PACKAGES: [&str; 11] = [
    "photoslibrary",
    "migratedphotolibrary",
    "migratedaplibrary",
    "photolibrary",
    "aplibrary",
    "lrdata",
    "lrcat-data",
    "lrlibrary",
    "cocatalog",
    "cosessiondb",
    "app",
];

fn is_package(folder: &Path) -> bool {
    let extension = folder.extension().unwrap_or_default();
    PACKAGES
        .iter()
        .any(|package| extension.eq_ignore_ascii_case(package))
}

/// The photos named, and those in any folder named or below it, with the
/// folders that could not be opened. A file named itself is kept whatever it
/// is, so that one which cannot be tagged is reported; in a folder it is
/// passed over.
pub fn find(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<String>) {
    let (mut photos, mut failures) = (Vec::new(), Vec::new());
    for path in paths {
        // `Pictures/*` names one without meaning to.
        if path.is_dir() && is_package(path) {
            failures.push(format!(
                "{}: it belongs to an app, so nothing in it is changed",
                path.display()
            ));
        } else if path.is_dir() {
            search(path, &mut photos, &mut failures);
        } else {
            photos.push(path.clone());
        }
    }
    photos.sort();
    photos.dedup();
    (photos, failures)
}

fn search(folder: &Path, photos: &mut Vec<PathBuf>, failures: &mut Vec<String>) {
    let mut look = || -> Result<()> {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            // Hidden ones include the `._` files macOS leaves on other disks,
            // which have a photo's name and are not one.
            if entry.file_name().as_encoded_bytes().starts_with(b".") {
                continue;
            }
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                if !is_package(&path) {
                    search(&path, photos, failures);
                }
            } else if home(&path).is_some() {
                photos.push(path);
            }
        }
        Ok(())
    };
    if let Err(error) = look() {
        failures.push(format!("{}: {error:#}", folder.display()));
    }
}

pub fn read(photo: &Path) -> Result<Taken> {
    let home = home(photo).context("this kind of file cannot be given a location")?;
    let mut taken = photo::read(BufReader::new(File::open(photo)?))?;
    if home == Home::Sidecar
        && let Some(xmp) = sidecar_text(&sidecar_path(photo))?
    {
        let edited = sidecar::read(&xmp);
        taken.located |= edited.located;
        taken.place = edited.place.or(taken.place);
        // A time corrected in Lightroom is only here, and the zone the camera
        // recorded no longer goes with it.
        let second = |time: DateTime| time.with().subsec_nanosecond(0).build().ok();
        if edited.wall.is_some() && edited.wall.and_then(second) != taken.wall {
            (taken.wall, taken.offset) = (edited.wall, None);
        }
    }
    Ok(taken)
}

pub fn write(photo: &Path, place: Place) -> Result<()> {
    match home(photo).context("this kind of file cannot be given a location")? {
        Home::Inside => match photo::change(BufReader::new(File::open(photo)?), place)? {
            Change::Within {
                at,
                bytes,
                header,
                pointer,
            } => add(photo, at, &bytes, header, pointer),
            Change::Swap { old, bytes } => replace(photo, |draft| swap(photo, old, &bytes, draft)),
        },
        Home::Sidecar => {
            let path = sidecar_path(photo);
            let xmp = sidecar::with_place(sidecar_text(&path)?.as_deref(), place)?;
            replace(&path, |draft| Ok(draft.write_all(xmp.as_bytes())?))
        }
    }
}

/// Writes only what is new, which on a camera's card can be a thousandth of
/// the photo. The disk has it before anything points to it.
fn add(photo: &Path, at: u64, bytes: &[u8], header: u64, pointer: [u8; 4]) -> Result<()> {
    if fs::metadata(photo)?.permissions().readonly() {
        bail!("it is read-only");
    }
    let file = File::options().write(true).open(photo)?;
    let length = file.metadata()?.len();
    let added = file.write_all_at(bytes, at).and_then(|()| file.sync_all());
    if let Err(error) = added {
        // The photo is whole; this takes off what was added to its end. What
        // was put in a JPEG's filler stays there, and is known for what it is.
        let _ = file.set_len(length);
        return Err(error.into());
    }
    file.write_all_at(&pointer, header)?;
    file.sync_all()?;
    Ok(())
}

fn swap(photo: &Path, old: Range<u64>, bytes: &[u8], draft: &mut File) -> Result<()> {
    let mut photo = File::open(photo)?;
    io::copy(&mut (&photo).take(old.start), draft)?;
    draft.write_all(bytes)?;
    photo.seek(SeekFrom::Start(old.end))?;
    io::copy(&mut photo, draft)?;
    Ok(())
}

/// Where Lightroom looks: `IMG_1.xmp` beside `IMG_1.CR3`. One already there in
/// capitals is that same one.
fn sidecar_path(photo: &Path) -> PathBuf {
    let capitals = photo.with_extension("XMP");
    if capitals.exists() {
        capitals
    } else {
        photo.with_extension("xmp")
    }
}

fn sidecar_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

fn replace(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    // Through a link to the file itself, which would otherwise be replaced by
    // a copy. A link to a disk that is not there must not be taken for a
    // sidecar that does not exist yet.
    let path = match fs::canonicalize(path) {
        Ok(path) => path,
        Err(error) if path.is_symlink() => {
            return Err(error).with_context(|| format!("following the link {}", path.display()));
        }
        Err(_) => path.to_owned(),
    };
    let folder = match path.parent() {
        Some(folder) if folder != Path::new("") => folder,
        _ => Path::new("."),
    };
    let mut draft = tempfile::Builder::new()
        .prefix(".photowalker")
        .tempfile_in(folder)?;
    let old = fs::metadata(&path).ok();
    if old.as_ref().is_some_and(|old| old.permissions().readonly()) {
        bail!("it is read-only");
    }
    write(draft.as_file_mut())?;
    match old {
        Some(old) => keep(&path, &old, &draft),
        // A temporary file is its owner's alone; a new sidecar is as readable
        // as any other new file. A camera's card has no permissions to set,
        // and may refuse.
        None => drop(draft.as_file().set_permissions(ordinary(folder)?)),
    }
    draft.as_file().sync_all()?;
    draft.persist(&path)?;
    Ok(())
}

/// Gives a file's replacement what the disk keeps beside its contents: who may
/// read it, when it was made, and Finder's tags. A disk that has no place for
/// one of them refuses it, which is no reason not to tag the photo.
fn keep(path: &Path, old: &Metadata, draft: &NamedTempFile) {
    use xattr::FileExt;
    let new = draft.as_file();
    let _ = new.set_permissions(old.permissions());
    for name in xattr::list(path).into_iter().flatten() {
        if let Ok(Some(value)) = xattr::get(path, &name) {
            let _ = new.set_xattr(&name, &value);
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::FileTimesExt;
        if let Ok(made) = old.created() {
            let _ = new.set_times(fs::FileTimes::new().set_created(made));
        }
        // A list of who else may, which macOS keeps apart from the rest.
        if let Ok(others) = exacl::getfacl(path, None)
            && !others.is_empty()
        {
            let _ = exacl::setfacl(&[draft.path()], &others, None);
        }
    }
}

/// A folder's permissions without the right to enter it.
fn ordinary(folder: &Path) -> Result<fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(folder)?.permissions().mode();
    Ok(fs::Permissions::from_mode(mode & 0o666))
}
