//! What a photo's file says about when and where it was taken, and putting a
//! place into one.
//!
//! A raw file is never rewritten: its place goes in an XMP sidecar, where
//! Lightroom keeps its own edits to it. A JPEG, a DNG or a TIFF has the place
//! put in the file, which is where Lightroom looks for theirs.

pub mod sidecar;
mod tiff;

use std::io::{Read, Seek};

use jiff::{civil::DateTime, tz::Offset};
use nom_exif::{Exif, ExifDateTime, ExifTag, MediaParser, MediaSource};

use crate::track::Place;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("its metadata cannot be read: {0}")]
    Unreadable(#[from] nom_exif::Error),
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
        "cr2" | "cr3" | "nef" | "arw" | "raf" | "pef" | "srw" | "iiq" => Some(Home::Sidecar),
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

/// Reads a photo's metadata, which is near the start of most, so little of
/// the file is read.
pub fn read(photo: impl Read + Seek) -> Result<Taken, Error> {
    let source = MediaSource::seekable(photo)?;
    let exif: Exif = match MediaParser::new().parse_exif(source) {
        Ok(exif) => exif.into(),
        Err(nom_exif::Error::ExifNotFound) => return Ok(Taken::default()),
        Err(error) => return Err(error.into()),
    };
    let time = exif
        .get(ExifTag::DateTimeOriginal)
        .and_then(|value| value.as_datetime());
    let offset = time.and_then(|time| match time {
        ExifDateTime::Aware(time) => Offset::from_seconds(time.offset().local_minus_utc()).ok(),
        ExifDateTime::Naive(_) => None,
    });
    Ok(Taken {
        wall: time.and_then(|time| time.into_naive().format("%FT%T").to_string().parse().ok()),
        offset,
        // An empty GPS block, as a camera with no fix writes, is no place.
        located: exif
            .gps_info()
            .and_then(|gps| gps.latitude_decimal())
            .is_some_and(f64::is_finite),
    })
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
        if head[1] == 0xe1 && body.starts_with(XMP) && sidecar::mentions_place(body) {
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
        // The reader wants more than this holds before it looks at anything.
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

    #[test]
    fn a_file_cut_short_is_refused_and_never_panics() {
        for file in [tiff_file(false), jpeg_file()] {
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
