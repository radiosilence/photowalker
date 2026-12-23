//! Photos as files: finding them, reading when they were taken, and writing
//! where. Each is replaced whole, so nothing that goes wrong half way can
//! leave a photo or a sidecar damaged.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use photowalker_core::{
    photo::{self, Home, Taken, sidecar},
    track::Place,
};

fn home(photo: &Path) -> Option<Home> {
    photo::home(photo.extension()?.to_str()?)
}

/// The photos named, and those in any folder named or below it. A file named
/// itself is kept whatever it is, so that one which cannot be tagged is
/// reported; in a folder it is passed over.
pub fn find(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut photos = Vec::new();
    for path in paths {
        if path.is_dir() {
            search(path, &mut photos)?;
        } else {
            photos.push(path.clone());
        }
    }
    photos.sort();
    photos.dedup();
    Ok(photos)
}

fn search(folder: &Path, photos: &mut Vec<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(folder).with_context(|| format!("{}", folder.display()))?;
    for entry in entries {
        let entry = entry?;
        // Hidden ones include the `._` files macOS leaves on other disks,
        // which have a photo's name and are not one.
        if entry.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let (path, kind) = (entry.path(), entry.file_type()?);
        if kind.is_dir() {
            search(&path, photos)?;
        } else if home(&path).is_some() {
            photos.push(path);
        }
    }
    Ok(())
}

pub fn read(photo: &Path) -> Result<Taken> {
    let home = home(photo).context("this kind of file cannot be given a location")?;
    let mut taken = photo::read(BufReader::new(File::open(photo)?))?;
    if home == Home::Sidecar
        && let Some(xmp) = sidecar_text(&sidecar_path(photo))?
    {
        taken.located |= sidecar::mentions_place(xmp.as_bytes());
    }
    Ok(taken)
}

pub fn write(photo: &Path, place: Place) -> Result<()> {
    match home(photo).context("this kind of file cannot be given a location")? {
        Home::Inside => replace(photo, &photo::with_place(&fs::read(photo)?, place)?),
        Home::Sidecar => {
            let path = sidecar_path(photo);
            let xmp = sidecar::with_place(sidecar_text(&path)?.as_deref(), place)?;
            replace(&path, xmp.as_bytes())
        }
    }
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

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    // Through a link to the file itself, which would otherwise be replaced
    // by a copy.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let folder = path.parent().context("it is in no folder")?;
    let mut draft = tempfile::Builder::new()
        .prefix(".photowalker")
        .tempfile_in(folder)?;
    match fs::metadata(&path) {
        Ok(old) if old.permissions().readonly() => bail!("it is read-only"),
        // A copy first, then the new contents, because a copy brings what
        // else macOS keeps with a file, such as Finder's tags.
        Ok(_) => {
            fs::copy(&path, draft.path())?;
            draft.as_file().set_len(0)?;
        }
        // A temporary file is its owner's alone; a new sidecar is as readable
        // as any other new file.
        Err(_) => draft.as_file().set_permissions(ordinary(folder)?)?,
    }
    draft.write_all(bytes)?;
    draft.as_file().sync_all()?;
    draft.persist(&path)?;
    Ok(())
}

/// A folder's permissions without the right to enter it.
fn ordinary(folder: &Path) -> Result<fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(folder)?.permissions().mode();
    Ok(fs::Permissions::from_mode(mode & 0o666))
}
