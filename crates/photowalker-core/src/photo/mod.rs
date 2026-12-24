//! What a photo's file says about when and where it was taken, and putting a
//! place into one.
//!
//! A raw file is never rewritten: its place goes in an XMP sidecar, where
//! Lightroom keeps its own edits to it. A JPEG, a DNG or a TIFF has the place
//! put in the file, which is where Lightroom looks for theirs.

mod read;
pub mod sidecar;
mod tiff;

use std::io;

use jiff::{civil::DateTime, tz::Offset};

pub use read::read;

use crate::track::Place;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("its metadata cannot be read: {0}")]
    Unreadable(#[from] nom_exif::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("it is damaged, or not the kind of file its name says")]
    Damaged,
    #[error("it has no room for a location")]
    Full,
    #[error("its XMP already holds a location, which only Lightroom or exiftool can change")]
    InXmp,
    #[error("its sidecar is not readable as XMP")]
    Sidecar,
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

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Taken {
    /// What the camera's clock showed.
    pub wall: Option<DateTime>,
    /// The time zone the camera recorded, which newer ones do.
    pub offset: Option<Offset>,
    /// Whether it already has a place.
    pub located: bool,
}

/// The whole of a JPEG, DNG or TIFF again, with its place in it. Nothing
/// already in the file moves, so a camera maker's private notes, which point
/// at each other by position, stay good.
pub fn with_place(photo: &[u8], place: Place) -> Result<Vec<u8>, Error> {
    if photo.starts_with(&[0xff, 0xd8]) {
        jpeg(photo, place)
    } else {
        tiff::with_place(photo, place)
    }
}

const EXIF: &[u8] = b"Exif\0\0";
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// A JPEG is a run of segments; the one marked Exif holds a small TIFF.
fn jpeg(photo: &[u8], place: Place) -> Result<Vec<u8>, Error> {
    let mut exif = None;
    let mut at = 2;
    loop {
        let head = photo.get(at..at + 4).ok_or(Error::Damaged)?;
        if head[0] != 0xff {
            return Err(Error::Damaged);
        }
        // The picture itself: the metadata is all before it.
        if head[1] == 0xda {
            break;
        }
        // Padding before a marker.
        if head[1] == 0xff {
            at += 1;
            continue;
        }
        let end = at + 2 + usize::from(u16::from_be_bytes([head[2], head[3]]));
        let body = photo.get(at + 4..end).ok_or(Error::Damaged)?;
        if head[1] == 0xe1 && body.starts_with(EXIF) && exif.is_none() {
            exif = Some((at, end));
        }
        if head[1] == 0xe1 && body.starts_with(XMP) && sidecar::has_place(&body[XMP.len()..]) {
            return Err(Error::InXmp);
        }
        at = end;
    }
    let (start, end) = exif.ok_or(Error::Damaged)?;
    let block = tiff::with_place(&photo[start + 4 + EXIF.len()..end], place)?;
    let length = u16::try_from(2 + EXIF.len() + block.len()).map_err(|_| Error::Full)?;
    Ok([
        &photo[..start],
        &[0xff, 0xe1],
        &length.to_be_bytes(),
        EXIF,
        &block,
        &photo[end..],
    ]
    .concat())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use nom_exif::{Exif, MediaParser, MediaSource};

    use super::*;

    const PLACE: Place = Place {
        latitude: -33.856_784,
        longitude: 151.215_297,
        altitude: Some(-4.5),
    };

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
        let block = [EXIF, &tiff_file(true)].concat();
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
    fn a_jpegs_picture_is_not_touched() {
        let file = jpeg_file();
        let tagged = with_place(&file, PLACE).expect("tag");
        assert!(tagged.ends_with(&file[file.len() - 9..]));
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
            let mut place = tiff::with_place(&tiff_file(true), PLACE).expect("place");
            place[4..8].copy_from_slice(&256_u32.to_be_bytes());
            place
        } else {
            b"MM\0\x2a\0\0\0\x08\0\0\0\0\0\0".to_vec()
        };
        let uuid = b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
        let canon = [&uuid[..], &boxed(b"CMT2", &time), &boxed(b"CMT4", &place)].concat();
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
        }
    }

    #[test]
    fn what_else_the_camera_knew_of_a_place_is_kept() {
        // A compass bearing and no fix.
        let mut file = tiff::with_place(&tiff_file(false), PLACE).expect("place");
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
        let tagged = tiff::with_place(&tiff_file(false), PLACE).expect("place");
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
