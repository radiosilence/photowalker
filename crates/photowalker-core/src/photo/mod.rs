//! What a photo's file says about when and where it was taken, and putting a
//! place into one.
//!
//! A raw file is never rewritten: its place goes in an XMP sidecar, where
//! Lightroom keeps its own edits to it. A JPEG, a DNG or a TIFF has the place
//! put in the file, which is where Lightroom looks for theirs.

mod preview;
mod read;
pub mod sidecar;
mod tiff;

use std::{
    io::{self, Cursor, Read, Seek, SeekFrom},
    ops::Range,
};

use jiff::{civil::DateTime, tz::Offset};

pub use preview::{Preview, preview};
pub use read::read;

use self::{read::take, tiff::Tiff};
use crate::track::Place;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("its metadata cannot be read")]
    Unreadable(#[from] nom_exif::Error),
    #[error(transparent)]
    Io(io::Error),
    #[error("it is damaged, or not the kind of file its name says")]
    Damaged,
    #[error("it has no room for a location")]
    Full,
    #[error("its XMP already holds a location, which only Lightroom or exiftool can change")]
    InXmp,
    #[error("its sidecar is not readable as XMP")]
    Sidecar,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        // It ends before something it says it holds.
        if error.kind() == io::ErrorKind::UnexpectedEof {
            Self::Damaged
        } else {
            Self::Io(error)
        }
    }
}

/// Where a kind of file keeps its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Home {
    Inside,
    Sidecar,
}

/// None is a kind that cannot be tagged. HEIC is one: Lightroom reads no
/// sidecar for it, and rewriting one means moving the picture about.
pub fn home(extension: &str) -> Option<Home> {
    match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "dng" | "tif" | "tiff" => Some(Home::Inside),
        "raf" | "cr2" | "cr3" | "nef" | "nrw" | "arw" | "sr2" | "srf" | "orf" | "ori" | "rw2"
        | "rwl" | "pef" | "srw" | "iiq" | "3fr" | "erf" | "gpr" => Some(Home::Sidecar),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Taken {
    /// What the camera's clock showed.
    pub wall: Option<DateTime>,
    /// The time zone the camera recorded, which newer ones do.
    pub offset: Option<Offset>,
    /// The camera's model.
    pub camera: Option<String>,
    /// Whether it already has a place.
    pub located: bool,
    /// The place, where it can be read.
    pub place: Option<Place>,
}

/// What to do to a photo's file to put its place in it. A camera maker's
/// private notes point at each other by position, so neither moves anything
/// within the metadata.
#[derive(Debug, PartialEq)]
pub enum Change {
    /// Write `bytes` at `at`, which is the end of the file or holds nothing,
    /// and once they are safe, `pointer` at `header`. Until then the photo is
    /// what it was.
    Within {
        at: u64,
        bytes: Vec<u8>,
        header: u64,
        pointer: [u8; 4],
    },
    /// Put `bytes` where `old` is, which moves all that follows.
    Swap { old: Range<u64>, bytes: Vec<u8> },
}

/// How to put a place in a JPEG, DNG or TIFF. Reads only its metadata, since
/// the photo can be large and the disk a camera's card.
pub fn change(mut photo: impl Read + Seek, place: Place) -> Result<Change, Error> {
    if take(&mut photo, 0)? == [0xff, 0xd8] {
        return jpeg(&mut photo, place);
    }
    let tiff = Tiff::read(&mut photo)?;
    let at = photo.seek(SeekFrom::End(0))?;
    // Directories start on an even byte.
    let even = at.next_multiple_of(2);
    let (addition, pointer) = tiff.addition(even, place)?;
    let mut bytes = vec![0; (even - at) as usize];
    bytes.extend(addition);
    Ok(Change::Within {
        at,
        bytes,
        header: HEADER,
        pointer,
    })
}

const EXIF: &[u8] = b"Exif\0\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// Where a TIFF says its first directory is.
const HEADER: u64 = 4;

/// A JPEG is a run of segments; the one marked Exif holds a small TIFF.
fn jpeg(photo: &mut (impl Read + Seek), place: Place) -> Result<Change, Error> {
    let mut exif = None;
    let mut at = 2;
    loop {
        let [mark, kind, high, low] = take(photo, at)?;
        if mark != 0xff {
            return Err(Error::Damaged);
        }
        // The picture itself: the metadata is all before it.
        if kind == 0xda {
            break;
        }
        // Padding before a marker.
        if kind == 0xff {
            at += 1;
            continue;
        }
        let length = u16::from_be_bytes([high, low]);
        if kind == 0xe1 {
            let mut body = vec![0; length.checked_sub(2).ok_or(Error::Damaged)?.into()];
            photo.read_exact(&mut body)?;
            if body.strip_prefix(XMP).is_some_and(sidecar::has_place) {
                return Err(Error::InXmp);
            }
            if exif.is_none()
                && let Some(block) = body.strip_prefix(EXIF)
            {
                exif = Some((at, block.to_vec()));
            }
        }
        at += 2 + u64::from(length);
    }
    let (start, mut block) = exif.ok_or(Error::Damaged)?;
    let base = start + 4 + EXIF.len() as u64;
    let end = base + block.len() as u64;
    let tiff = Tiff::read(&mut Cursor::new(&block))?;
    if let Some(filler) = tiff.filler(&block) {
        let (bytes, pointer) = tiff.addition(filler as u64, place)?;
        if filler + bytes.len() <= block.len() {
            return Ok(Change::Within {
                at: base + filler as u64,
                bytes,
                header: base + HEADER,
                pointer,
            });
        }
    }
    block.resize(block.len().next_multiple_of(2), 0);
    let (addition, pointer) = tiff.addition(block.len() as u64, place)?;
    block.extend(addition);
    block[4..8].copy_from_slice(&pointer);
    let length = u16::try_from(2 + EXIF.len() + block.len()).map_err(|_| Error::Full)?;
    Ok(Change::Swap {
        old: start..end,
        bytes: [&[0xff, 0xe1], &length.to_be_bytes()[..], EXIF, &block].concat(),
    })
}

#[cfg(test)]
mod tests {
    use nom_exif::{Exif, MediaParser, MediaSource};

    use super::*;

    const PLACE: Place = Place {
        latitude: -33.856_784,
        longitude: 151.215_297,
        altitude: Some(-4.5),
    };

    /// The whole file with the change made.
    fn with_place(photo: &[u8], place: Place) -> Result<Vec<u8>, Error> {
        let mut file = photo.to_vec();
        let mut put = |at: usize, bytes: &[u8]| {
            file.resize(file.len().max(at + bytes.len()), 0);
            file[at..at + bytes.len()].copy_from_slice(bytes);
        };
        match change(Cursor::new(photo), place)? {
            Change::Within {
                at,
                bytes,
                header,
                pointer,
            } => {
                put(at as usize, &bytes);
                put(header as usize, &pointer);
            }
            Change::Swap { old, bytes } => {
                file.splice(old.start as usize..old.end as usize, bytes);
            }
        }
        Ok(file)
    }

    /// A TIFF with a capture time, its zone, and a pointer to nothing it
    /// understands, standing in for a maker's note.
    fn tiff_file(big_endian: bool) -> Vec<u8> {
        let two = |n: u16| {
            if big_endian {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            }
        };
        let four = |n: u32| {
            if big_endian {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            }
        };
        let mut file = Vec::new();
        file.extend(if big_endian { b"MM" } else { b"II" });
        file.extend(two(42));
        file.extend(four(8));
        let entry = |tag: u16, kind: u16, count: u32, value: u32| {
            [&two(tag)[..], &two(kind), &four(count), &four(value)].concat()
        };
        // IFD0 at 8: only a pointer to the Exif block at 26.
        file.extend(two(1));
        file.extend(entry(0x8769, 4, 1, 26));
        file.extend(four(0));
        // Two values after its 30 bytes, at 56.
        file.extend(two(2));
        file.extend(entry(0x9003, 2, 20, 56));
        file.extend(entry(0x9011, 2, 7, 76));
        file.extend(four(0));
        file.extend(b"2026:12:15 09:52:30\0");
        file.extend(b"+02:00\0\0");
        // nom-exif, which checks what is written, wants more than this holds.
        file.resize(256, 0);
        file
    }

    fn jpeg_file() -> Vec<u8> {
        jpeg_of(&tiff_file(true))
    }

    fn jpeg_of(tiff: &[u8]) -> Vec<u8> {
        let block = [EXIF, tiff].concat();
        let length = u16::try_from(block.len() + 2).expect("small");
        [
            &[0xff, 0xd8, 0xff, 0xe1][..],
            &length.to_be_bytes(),
            &block,
            &[0xff, 0xda, 0, 2, 1, 2, 3, 0xff, 0xd9],
        ]
        .concat()
    }

    fn gps(file: &[u8]) -> (f64, f64, Option<f64>) {
        let source = MediaSource::seekable(Cursor::new(file.to_vec())).expect("source");
        let exif: Exif = MediaParser::new().parse_exif(source).expect("exif").into();
        let gps = exif.gps_info().expect("gps");
        (
            gps.latitude_decimal().expect("latitude"),
            gps.longitude_decimal().expect("longitude"),
            gps.altitude_meters(),
        )
    }

    #[test]
    fn a_photo_says_when_it_was_taken_and_in_what_zone() {
        for file in [tiff_file(false), tiff_file(true), jpeg_file()] {
            let taken = read(Cursor::new(file)).expect("read");
            assert_eq!(taken.wall, "2026-12-15T09:52:30".parse().ok());
            assert_eq!(taken.offset.map(Offset::seconds), Some(7200));
            assert!(!taken.located);
        }
    }

    #[test]
    fn a_place_goes_in_and_everything_else_stays() {
        for file in [tiff_file(false), tiff_file(true), jpeg_file()] {
            let tagged = with_place(&file, PLACE).expect("tag");
            let (latitude, longitude, altitude) = gps(&tagged);
            assert!((latitude - PLACE.latitude).abs() < 1e-7, "{latitude}");
            assert!((longitude - PLACE.longitude).abs() < 1e-7, "{longitude}");
            assert_eq!(altitude, PLACE.altitude);
            let taken = read(Cursor::new(tagged.clone())).expect("read");
            assert_eq!(taken.wall, "2026-12-15T09:52:30".parse().ok());
            assert!(taken.located);
            let place = taken.place.expect("place");
            assert!((place.latitude - PLACE.latitude).abs() < 1e-7);
            assert!((place.longitude - PLACE.longitude).abs() < 1e-7);
            assert_eq!(place.altitude, PLACE.altitude);

            let again = with_place(
                &tagged,
                Place {
                    latitude: 1.0,
                    ..PLACE
                },
            )
            .expect("again");
            assert!((gps(&again).0 - 1.0).abs() < 1e-7);
        }
    }

    #[test]
    fn a_photo_says_which_camera_took_it() {
        // A new first directory at 100, with the model and the old one's entry.
        let mut file = tiff_file(false);
        let exif = file[10..22].to_vec();
        file[4..8].copy_from_slice(&100_u32.to_le_bytes());
        file.truncate(100);
        file.extend([2, 0, 0x10, 1, 2, 0, 36, 0, 0, 0, 130, 0, 0, 0]);
        file.extend(exif);
        file.extend([0; 4]);
        file.extend(b"RICOH IMAGING COMPANY GR III\0rubbish");
        let taken = read(Cursor::new(file)).expect("read");
        assert_eq!(
            taken.camera.as_deref(),
            Some("RICOH IMAGING COMPANY GR III")
        );
        assert!(taken.wall.is_some());
    }

    #[test]
    fn a_directory_that_ends_the_file_need_not_say_there_is_no_other() {
        // The time first, then a last directory of one entry that points to it.
        let mut file = tiff_file(false);
        file.truncate(76);
        file[8..22].fill(0);
        file[4..8].copy_from_slice(&76_u32.to_le_bytes());
        file.extend([1, 0, 3, 0x90, 2, 0, 20, 0, 0, 0, 56, 0, 0, 0]);
        let taken = read(Cursor::new(file)).expect("read");
        assert_eq!(taken.wall, "2026-12-15T09:52:30".parse().ok());
    }

    #[test]
    fn a_jpegs_picture_is_not_touched() {
        let file = jpeg_file();
        let tagged = with_place(&file, PLACE).expect("tag");
        assert!(tagged.ends_with(&file[file.len() - 9..]));
    }

    #[test]
    fn a_damaged_entry_is_not_moved_to_the_front() {
        // A second entry, of no tag or kind there is.
        let mut file = tiff_file(false);
        file.splice(8..22, [&[2, 0][..], &file[10..22], &[0; 12]].concat());
        let tagged = with_place(&file, PLACE).expect("tag");
        let first = u32::from_le_bytes(tagged[4..8].try_into().expect("four")) as usize;
        assert_eq!(tagged[first + 2..first + 4], [0x69, 0x87]);
    }

    #[test]
    fn a_place_goes_in_the_filler_of_a_camera_that_leaves_no_room() {
        // As long as the metadata of a Nikon and of a Fujifilm.
        let filled = |filler: &dyn Fn(usize) -> u8, length: usize| {
            let mut tiff = tiff_file(false);
            // The last of its values, the zone, ends here.
            tiff.truncate(83);
            tiff.extend((0..length - 83).map(filler));
            jpeg_of(&tiff)
        };
        let count = |i: usize| (i / 2 % 128) as u8 | ((i % 2) as u8) << 7;
        for file in [filled(&|_| 0, 65_518), filled(&count, 65_440)] {
            let tagged = with_place(&file, PLACE).expect("tag");
            assert_eq!(tagged.len(), file.len());
            assert!((gps(&tagged).0 - PLACE.latitude).abs() < 1e-7);
            assert_eq!(tagged[20..12 + 83], file[20..12 + 83]);
            assert_eq!(tagged[1000..], file[1000..]);
            let again = with_place(&tagged, PLACE).expect("again");
            assert_eq!(again.len(), file.len());
        }
        // A run that was stopped before it pointed to the place it wrote, twice.
        let mut stopped = filled(&count, 65_440);
        for altitude in [None, Some(3.0)] {
            let place = Place { altitude, ..PLACE };
            let Ok(Change::Within { at, bytes, .. }) = change(Cursor::new(&stopped), place) else {
                panic!("not in the filler");
            };
            stopped[at as usize..at as usize + bytes.len()].copy_from_slice(&bytes);
        }
        let tagged = with_place(&stopped, PLACE).expect("after a stopped run");
        assert_eq!(tagged.len(), stopped.len());
        assert!((gps(&tagged).0 - PLACE.latitude).abs() < 1e-7);
        // What does not repeat may be something.
        let mut file = filled(&|_| 0, 65_518);
        file[60_000] = 1;
        assert!(matches!(with_place(&file, PLACE), Err(Error::Full)));
    }

    #[test]
    fn a_small_copy_of_the_picture_is_not_taken_for_filler() {
        // A second directory at 100 that points to one among the zeros.
        let mut tiff = tiff_file(false);
        tiff.resize(65_518, 0);
        tiff[22..26].copy_from_slice(&100_u32.to_le_bytes());
        tiff[100] = 2;
        for (at, tag, value) in [(102, 0x201_u16, 40_000_u32), (114, 0x202, 20_000)] {
            tiff[at..at + 2].copy_from_slice(&tag.to_le_bytes());
            tiff[at + 2] = 4;
            tiff[at + 4] = 1;
            tiff[at + 8..at + 12].copy_from_slice(&value.to_le_bytes());
        }
        let change = change(Cursor::new(jpeg_of(&tiff)), PLACE).expect("tag");
        assert!(matches!(change, Change::Within { at: 60_012, .. }));
    }

    /// A CR3 as far as its metadata goes: Canon's box in `moov`, holding the
    /// time and the place as TIFFs of their own.
    fn cr3_file(located: bool) -> Vec<u8> {
        let boxed = |kind: &[u8], body: &[u8]| {
            let length = u32::try_from(body.len() + 8).expect("small").to_be_bytes();
            [&length[..], kind, body].concat()
        };
        // The Exif directory of a TIFF is at 26; here it is the first.
        let mut time = tiff_file(true);
        time[4..8].copy_from_slice(&26_u32.to_be_bytes());
        let place = if located {
            let mut place = with_place(&tiff_file(true), PLACE).expect("place");
            place[4..8].copy_from_slice(&256_u32.to_be_bytes());
            place
        } else {
            b"MM\0\x2a\0\0\0\x08\0\0\0\0\0\0".to_vec()
        };
        let uuid = b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
        let canon = [
            &uuid[..],
            &boxed(b"CMT1", b"damaged"),
            &boxed(b"CMT2", &time),
            &boxed(b"CMT4", &place),
        ]
        .concat();
        let moov = boxed(b"moov", &boxed(b"uuid", &canon));
        [boxed(b"ftyp", b"crx \0\0\0\x01"), moov].concat()
    }

    #[test]
    fn a_cr3_says_its_zone_and_whether_it_has_a_place() {
        for located in [false, true] {
            let taken = read(Cursor::new(cr3_file(located))).expect("read");
            assert_eq!(taken.wall, "2026-12-15T09:52:30".parse().ok());
            assert_eq!(taken.offset.map(Offset::seconds), Some(7200));
            assert_eq!(taken.located, located);
            assert_eq!(taken.place.is_some(), located);
        }
    }

    #[test]
    fn what_else_the_camera_knew_of_a_place_is_kept() {
        // A compass bearing and no fix.
        let mut file = with_place(&tiff_file(false), PLACE).expect("place");
        let latitude = file[256..]
            .windows(4)
            .position(|entry| entry == [2, 0, 5, 0])
            .expect("latitude")
            + 256;
        file[latitude] = 17;
        assert!(!read(Cursor::new(&file)).expect("read").located);
        let tagged = with_place(&file, PLACE).expect("tag");
        assert!(read(Cursor::new(&tagged)).expect("read").located);
        let source = MediaSource::seekable(Cursor::new(tagged)).expect("source");
        let exif: Exif = MediaParser::new().parse_exif(source).expect("exif").into();
        assert!(exif.get(nom_exif::ExifTag::GPSImgDirection).is_some());
    }

    #[test]
    fn a_broken_or_empty_place_does_not_hide_the_time() {
        let tagged = with_place(&tiff_file(false), PLACE).expect("place");
        let at = |entry: [u8; 4]| {
            let found = tagged[256..].windows(4).position(|bytes| bytes == entry);
            found.expect("entry") + 256
        };
        let mut astray = tagged.clone();
        astray[at([0x25, 0x88, 4, 0]) + 8..][..4].copy_from_slice(&[0xff; 4]);
        let mut empty = tagged.clone();
        empty[at([2, 0, 5, 0]) + 4..][..8].copy_from_slice(&[0; 8]);
        for file in [astray, empty] {
            let taken = read(Cursor::new(file)).expect("read");
            assert_eq!(taken.wall, "2026-12-15T09:52:30".parse().ok());
            assert!(!taken.located);
        }
    }

    #[test]
    fn a_file_cut_short_is_refused_and_never_panics() {
        for file in [tiff_file(false), jpeg_file(), cr3_file(true)] {
            for end in 0..file.len() {
                let _ = with_place(&file[..end], PLACE);
                let _ = read(Cursor::new(file[..end].to_vec()));
            }
        }
        assert!(matches!(
            with_place(b"\xff\xd8\xff\xe1", PLACE),
            Err(Error::Damaged)
        ));
    }
}
