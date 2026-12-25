//! When a photo was taken, by seeking to the few values that say so.
//!
//! JPEGs and nearly every raw kind hold the same thing, a small TIFF, and
//! differ in where it starts. HEIC does not, and is left to nom-exif, which
//! is not used for the rest: it reads a file up to its first directory, which
//! in a tagged DNG is all of it, and sees neither the time zone nor the
//! location in a CR3.

use std::{
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

use jiff::{civil::DateTime, tz::Offset};
use nom_exif::{Exif, ExifDateTime, ExifTag, MediaParser, MediaSource};

use super::{
    EXIF, Error, Taken,
    tiff::{ENTRY, Order},
};
use crate::track::Place;

const EXIF_DIRECTORY: u16 = 0x8769;
const GPS_DIRECTORY: u16 = 0x8825;
const MODEL: u16 = 0x0110;
const TAKEN: u16 = 0x9003;
const ZONE: u16 = 0x9010;
const ZONE_TAKEN: u16 = 0x9011;
const SOUTH: u16 = 1;
const LATITUDE: u16 = 2;
const WEST: u16 = 3;
const LONGITUDE: u16 = 4;
const BELOW: u16 = 5;
const ALTITUDE: u16 = 6;

/// Canon's box in a CR3 for the metadata.
const CANON: [u8; 16] = *b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";

pub type Entry = [u8; ENTRY];

/// Reads a photo's metadata. The kind is told from the bytes, not the name.
pub fn read(mut photo: impl Read + Seek) -> Result<Taken, Error> {
    let mut head = Vec::new();
    photo.by_ref().take(12).read_to_end(&mut head)?;
    if head.starts_with(&[0xff, 0xd8]) {
        jpeg(&mut photo, 0)
    } else if head.starts_with(b"FUJIFILM") {
        // A RAF says where the JPEG inside it is.
        let start = u32::from_be_bytes(take(&mut photo, 84)?);
        jpeg(&mut photo, start.into())
    } else if head.ends_with(b"ftypcrx ") {
        cr3(&mut photo)
    } else if head.starts_with(b"II") || head.starts_with(b"MM") {
        tiff(&mut photo, 0)
    } else {
        photo.seek(SeekFrom::Start(0))?;
        heic(photo)
    }
}

pub fn take<const N: usize>(photo: &mut (impl Read + Seek), at: u64) -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    photo.seek(SeekFrom::Start(at))?;
    photo.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn jpeg(photo: &mut (impl Read + Seek), start: u64) -> Result<Taken, Error> {
    match exif(photo, start)? {
        Some(base) => tiff(photo, base),
        None => Ok(Taken::default()),
    }
}

/// Where the TIFF in a JPEG's metadata is, if there is any.
pub fn exif(photo: &mut (impl Read + Seek), start: u64) -> Result<Option<u64>, Error> {
    let mut at = start + 2;
    loop {
        let head: [u8; 4] = take(photo, at)?;
        match head {
            [0xff, 0xff, ..] => at += 1,
            // The picture: there was no metadata.
            [0xff, 0xda, ..] => return Ok(None),
            [0xff, kind, high, low] => {
                if kind == 0xe1 && take::<6>(photo, at + 4)? == EXIF {
                    return Ok(Some(at + 10));
                }
                at += 2 + u64::from(u16::from_be_bytes([high, low]));
            }
            _ => return Err(Error::Damaged),
        }
    }
}

fn tiff(photo: &mut (impl Read + Seek), base: u64) -> Result<Taken, Error> {
    let block = Block::open(photo, base)?;
    let (first, _) = block.first(photo)?;
    let exif = block.below(photo, &first, EXIF_DIRECTORY)?;
    // Only the time is needed, so a broken GPS directory is as good as none.
    let gps = block
        .below(photo, &first, GPS_DIRECTORY)
        .unwrap_or_default();
    // Some old raws keep the time in the first directory.
    let (mut wall, mut offset) = block.time(photo, &exif);
    if wall.is_none() {
        (wall, offset) = block.time(photo, &first);
    }
    Ok(Taken {
        wall,
        offset,
        camera: block.text(photo, &first, MODEL),
        located: block.located(photo, &gps),
        place: block.place(photo, &gps),
    })
}

/// A CR3 is boxes in boxes. Canon's holds a TIFF for each directory.
fn cr3(photo: &mut (impl Read + Seek)) -> Result<Taken, Error> {
    let canon = canon(photo)?;
    let find = |photo: &mut _, kind| -> Result<_, Error> {
        Ok(boxes(photo, canon.clone(), kind)?.into_iter().next())
    };
    let mut taken = Taken::default();
    if let Some((base, _)) = find(photo, *b"CMT1")? {
        // Not knowing the camera is no reason to refuse its photo.
        taken.camera = Block::open(photo, base).ok().and_then(|block| {
            let (first, _) = block.first(photo).ok()?;
            block.text(photo, &first, MODEL)
        });
    }
    if let Some((base, _)) = find(photo, *b"CMT2")? {
        let block = Block::open(photo, base)?;
        let (exif, _) = block.first(photo)?;
        (taken.wall, taken.offset) = block.time(photo, &exif);
    }
    if let Some((base, _)) = find(photo, *b"CMT4")? {
        let block = Block::open(photo, base)?;
        let (gps, _) = block.first(photo)?;
        taken.located = block.located(photo, &gps);
        taken.place = block.place(photo, &gps);
    }
    Ok(taken)
}

/// What Canon's box in a CR3 holds.
pub fn canon(photo: &mut (impl Read + Seek)) -> Result<Range<u64>, Error> {
    let end = photo.seek(SeekFrom::End(0))?;
    let first = |found: Vec<_>| found.into_iter().next().ok_or(Error::Damaged);
    let (start, end) = first(boxes(photo, 0..end, *b"moov")?)?;
    let (start, end) = first(boxes(photo, start..end, *b"uuid")?)?;
    if take(photo, start)? != CANON {
        return Err(Error::Damaged);
    }
    Ok(start + 16..end)
}

/// Where the contents of each box of a kind start and end. What follows a
/// damaged box cannot be found.
pub fn boxes(
    photo: &mut (impl Read + Seek),
    within: Range<u64>,
    kind: [u8; 4],
) -> Result<Vec<(u64, u64)>, Error> {
    let Range { start: mut at, end } = within;
    let mut found = Vec::new();
    while at + 8 <= end {
        let [a, b, c, d, name @ ..] = take::<8>(photo, at)?;
        let (header, length) = match u32::from_be_bytes([a, b, c, d]) {
            0 => (8, end - at),
            1 => (16, u64::from_be_bytes(take(photo, at + 8)?)),
            length => (8, length.into()),
        };
        if length < header || length > end - at {
            if found.is_empty() {
                return Err(Error::Damaged);
            }
            break;
        }
        if name == kind {
            found.push((at + header, at + length));
        }
        at += length;
    }
    Ok(found)
}

fn heic(photo: impl Read + Seek) -> Result<Taken, Error> {
    let exif: Exif = match MediaParser::new().parse_exif(MediaSource::seekable(photo)?) {
        Ok(exif) => exif.into(),
        Err(nom_exif::Error::ExifNotFound) => return Ok(Taken::default()),
        Err(error) => return Err(error.into()),
    };
    let time = exif
        .get(ExifTag::DateTimeOriginal)
        .and_then(|value| value.as_datetime());
    let offset = match time {
        Some(ExifDateTime::Aware(time)) => {
            Offset::from_seconds(time.offset().local_minus_utc()).ok()
        }
        _ => None,
    };
    let wall = |time: ExifDateTime| time.into_naive().format("%FT%T").to_string().parse().ok();
    let gps = exif.gps_info();
    let latitude = gps.and_then(|gps| gps.latitude_decimal());
    Ok(Taken {
        wall: time.and_then(wall),
        offset,
        camera: exif.get(ExifTag::Model).and_then(|model| {
            Some(
                model
                    .as_str()?
                    .replace(char::is_control, "")
                    .trim()
                    .to_owned(),
            )
        }),
        located: latitude.is_some_and(f64::is_finite),
        place: gps.zip(latitude).and_then(|(gps, latitude)| {
            Place::new(latitude, gps.longitude_decimal()?, gps.altitude_meters())
        }),
    })
}

/// A TIFF somewhere in a file. Positions inside it count from its start.
pub struct Block {
    base: u64,
    pub order: Order,
}

impl Block {
    pub fn open(photo: &mut (impl Read + Seek), base: u64) -> Result<Self, Error> {
        let order = Order::of(&take::<2>(photo, base)?).ok_or(Error::Damaged)?;
        Ok(Self { base, order })
    }

    pub fn number(&self, bytes: &[u8], at: usize) -> u32 {
        self.order.read_four(bytes, at).unwrap_or_default()
    }

    /// Where the first directory is.
    pub fn start(&self, photo: &mut (impl Read + Seek)) -> Result<u32, Error> {
        self.pointer(photo, 4)
    }

    pub fn pointer(&self, photo: &mut (impl Read + Seek), at: u32) -> Result<u32, Error> {
        Ok(self.number(&take::<4>(photo, self.base + u64::from(at))?, 0))
    }

    pub fn first(&self, photo: &mut (impl Read + Seek)) -> Result<(Vec<Entry>, u32), Error> {
        let start = self.start(photo)?;
        self.directory(photo, start)
    }

    /// A directory's entries, and where the next directory is. One at the very
    /// end of a file can lack the second, which is as good as there being none.
    pub fn directory(
        &self,
        photo: &mut (impl Read + Seek),
        at: u32,
    ) -> Result<(Vec<Entry>, u32), Error> {
        let count = take::<2>(photo, self.base + u64::from(at))?;
        let count = usize::from(self.order.read_two(&count, 0).unwrap_or_default());
        let mut entries = vec![[0; ENTRY]; count];
        photo.read_exact(entries.as_flattened_mut())?;
        let mut next = Vec::new();
        photo.by_ref().take(4).read_to_end(&mut next)?;
        Ok((entries, self.number(&next, 0)))
    }

    pub fn tag(&self, entry: &Entry) -> u16 {
        self.order.read_two(entry, 0).unwrap_or_default()
    }

    /// How many bytes an entry's values take. None is a kind of value that
    /// TIFF does not have.
    pub fn length(&self, entry: &Entry) -> Option<u64> {
        let each = match self.order.read_two(entry, 2)? {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        Some(each * u64::from(self.number(entry, 4)))
    }

    /// The number an entry holds, when it holds one and in itself.
    pub fn single(&self, entry: &Entry) -> Option<u64> {
        match (self.order.read_two(entry, 2)?, self.number(entry, 4)) {
            (3, 1) => self.order.read_two(entry, 8).map(u64::from),
            (4, 1) => Some(self.number(entry, 8).into()),
            _ => None,
        }
    }

    pub fn entry<'a>(&self, directory: &'a [Entry], tag: u16) -> Option<&'a Entry> {
        directory.iter().find(|entry| self.tag(entry) == tag)
    }

    /// The directory an entry points to; empty when there is no such entry.
    pub fn below(
        &self,
        photo: &mut (impl Read + Seek),
        directory: &[Entry],
        tag: u16,
    ) -> Result<Vec<Entry>, Error> {
        match self.entry(directory, tag) {
            Some(entry) => Ok(self.directory(photo, self.number(entry, 8))?.0),
            None => Ok(Vec::new()),
        }
    }

    /// None also when the entry points outside the file.
    fn text(
        &self,
        photo: &mut (impl Read + Seek),
        directory: &[Entry],
        tag: u16,
    ) -> Option<String> {
        let entry = self.entry(directory, tag)?;
        // Longer than any date and time, or the name of any camera.
        let length = self.number(entry, 4).min(64);
        let mut bytes = Vec::new();
        if length <= 4 {
            bytes.extend(&entry[8..8 + length as usize]);
        } else {
            let start = self.base + u64::from(self.number(entry, 8));
            photo.seek(SeekFrom::Start(start)).ok()?;
            photo
                .by_ref()
                .take(length.into())
                .read_to_end(&mut bytes)
                .ok()?;
        }
        // What follows the first NUL is left over from something else.
        let text = bytes.split(|byte| *byte == 0).next()?;
        let text = String::from_utf8_lossy(text).replace(char::is_control, "");
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    fn time(
        &self,
        photo: &mut (impl Read + Seek),
        directory: &[Entry],
    ) -> (Option<DateTime>, Option<Offset>) {
        let wall = self
            .text(photo, directory, TAKEN)
            .and_then(|text| DateTime::strptime("%Y:%m:%d %H:%M:%S", text).ok());
        let zone = self
            .text(photo, directory, ZONE_TAKEN)
            .or_else(|| self.text(photo, directory, ZONE));
        (wall, zone.and_then(|zone| crate::clock::offset(&zone)))
    }

    /// Whether a GPS directory holds a place. A camera with no fix can write
    /// one that is empty, or a latitude of no numbers, or of nothing over
    /// nothing.
    fn located(&self, photo: &mut (impl Read + Seek), gps: &[Entry]) -> bool {
        let Some(entry) = self.entry(gps, LATITUDE) else {
            return false;
        };
        let start = self.number(entry, 8);
        if self.number(entry, 4) != 3 || start == 0 {
            return false;
        }
        take::<8>(photo, self.base + u64::from(start))
            .is_ok_and(|degrees| self.number(&degrees, 4) != 0)
    }

    /// The place a GPS directory holds, if it is whole.
    fn place(&self, photo: &mut (impl Read + Seek), gps: &[Entry]) -> Option<Place> {
        if !self.located(photo, gps) {
            return None;
        }
        let latitude = self.angle(photo, gps, LATITUDE, (SOUTH, b'S'))?;
        let longitude = self.angle(photo, gps, LONGITUDE, (WEST, b'W'))?;
        let below = self.entry(gps, BELOW).is_some_and(|entry| entry[8] == 1);
        let altitude = self
            .entry(gps, ALTITUDE)
            .and_then(|entry| self.fraction(photo, self.number(entry, 8)))
            .map(|metres| if below { -metres } else { metres });
        Place::new(latitude, longitude, altitude)
    }

    /// Degrees, minutes and seconds, and the letter that makes them negative.
    fn angle(
        &self,
        photo: &mut (impl Read + Seek),
        gps: &[Entry],
        tag: u16,
        (side, negative): (u16, u8),
    ) -> Option<f64> {
        let entry = self.entry(gps, tag).filter(|e| self.number(*e, 4) == 3)?;
        let start = self.number(entry, 8);
        let mut total = 0.0;
        for (i, size) in [(0, 1.0), (1, 60.0), (2, 3600.0)] {
            total += self.fraction(photo, start.checked_add(i * 8)?)? / size;
        }
        let side = self.entry(gps, side)?;
        Some(if side[8] == negative { -total } else { total })
    }

    /// Nothing over nothing is how some cameras write no seconds.
    fn fraction(&self, photo: &mut (impl Read + Seek), at: u32) -> Option<f64> {
        let bytes = take::<8>(photo, self.base + u64::from(at)).ok()?;
        match (self.number(&bytes, 0), self.number(&bytes, 4)) {
            (0, 0) => Some(0.0),
            (_, 0) => None,
            (over, under) => Some(f64::from(over) / f64::from(under)),
        }
    }
}
