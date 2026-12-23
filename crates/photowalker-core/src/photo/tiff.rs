//! Putting a place into a TIFF, which is what a DNG is and what a JPEG's
//! metadata is.
//!
//! A TIFF is a directory of entries that point into the file by position. So
//! the place, and a new copy of the first directory that points to it, go on
//! the end, and the header is pointed at the copy. All else stays where it is.

use super::{Error, sidecar};
use crate::track::Place;

const GPS: u16 = 0x8825;
const XMP: u16 = 700;
/// Which way the camera faced, and by which north: all that a new place leaves
/// true. The rest, such as the map datum, tells of how the old one was found.
const FACING: [u16; 2] = [16, 17];
pub const ENTRY: usize = 12;

const BYTE: u16 = 1;
const ASCII: u16 = 2;
const LONG: u16 = 4;
const RATIONAL: u16 = 5;

#[derive(Clone, Copy)]
pub struct Order {
    big: bool,
}

impl Order {
    /// Which end numbers start from, by a TIFF's first two bytes.
    pub fn of(file: &[u8]) -> Option<Self> {
        match file.get(..2)? {
            b"MM" => Some(Self { big: true }),
            b"II" => Some(Self { big: false }),
            _ => None,
        }
    }

    fn two(self, n: u16) -> [u8; 2] {
        if self.big {
            n.to_be_bytes()
        } else {
            n.to_le_bytes()
        }
    }

    fn four(self, n: u32) -> [u8; 4] {
        if self.big {
            n.to_be_bytes()
        } else {
            n.to_le_bytes()
        }
    }

    pub fn read_two(self, file: &[u8], at: usize) -> Option<u16> {
        let bytes = file.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    }

    pub fn read_four(self, file: &[u8], at: usize) -> Option<u32> {
        let bytes = file.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    }

    fn entry(self, tag: u16, kind: u16, count: u32, value: [u8; 4]) -> [u8; ENTRY] {
        let mut entry = [0; ENTRY];
        entry[..2].copy_from_slice(&self.two(tag));
        entry[2..4].copy_from_slice(&self.two(kind));
        entry[4..8].copy_from_slice(&self.four(count));
        entry[8..].copy_from_slice(&value);
        entry
    }
}

pub fn with_place(file: &[u8], place: Place) -> Result<Vec<u8>, Error> {
    let order = Order::of(file).ok_or(Error::Damaged)?;
    // 43 is BigTIFF, whose directories are another shape.
    if order.read_two(file, 2) != Some(42) {
        return Err(Error::Damaged);
    }
    let start = order.read_four(file, 4).ok_or(Error::Damaged)?;
    let (mut entries, next) = directory(order, file, start).ok_or(Error::Damaged)?;
    let tag = |entry: &[u8; ENTRY]| order.read_two(entry, 0).unwrap_or_default();
    if entries
        .iter()
        .any(|e| tag(e) == XMP && xmp_has_place(order, file, e))
    {
        return Err(Error::InXmp);
    }

    let mut out = file.to_vec();
    // Directories start on an even byte.
    out.resize(out.len().next_multiple_of(2), 0);
    let gps = u32::try_from(out.len()).map_err(|_| Error::Full)?;
    // Their values stay where they are, so the entries can be copied.
    let kept: Vec<_> = entries
        .iter()
        .find(|entry| tag(entry) == GPS)
        .and_then(|entry| directory(order, file, order.read_four(entry, 8)?))
        .map(|(old, _)| {
            old.into_iter()
                .filter(|entry| FACING.contains(&tag(entry)))
                .collect()
        })
        .unwrap_or_default();
    out.extend(gps_directory(order, gps, place, &kept)?);

    entries.retain(|entry| tag(entry) != GPS);
    entries.push(order.entry(GPS, LONG, 1, order.four(gps)));
    // Readers may search the entries, so they are kept in order.
    entries.sort_by_key(tag);
    let first = u32::try_from(out.len()).map_err(|_| Error::Full)?;
    let count = u16::try_from(entries.len()).map_err(|_| Error::Full)?;
    out.extend(order.two(count));
    out.extend(entries.concat());
    out.extend(order.four(next));
    out[4..8].copy_from_slice(&order.four(first));
    Ok(out)
}

/// A directory's entries, and where the next directory is.
fn directory(order: Order, file: &[u8], start: u32) -> Option<(Vec<[u8; ENTRY]>, u32)> {
    let start = usize::try_from(start).ok()?;
    let count = usize::from(order.read_two(file, start)?);
    let end = start + 2 + count * ENTRY;
    let (entries, _) = file.get(start + 2..end)?.as_chunks::<ENTRY>();
    Some((entries.to_vec(), order.read_four(file, end)?))
}

fn xmp_has_place(order: Order, file: &[u8], entry: &[u8]) -> bool {
    let packet = || {
        let length = usize::try_from(order.read_four(entry, 4)?).ok()?;
        let start = usize::try_from(order.read_four(entry, 8)?).ok()?;
        file.get(start..start.checked_add(length)?)
    };
    packet().is_some_and(sidecar::has_place)
}

/// The GPS directory to stand at `start`, followed by the values that do not
/// fit in its entries.
fn gps_directory(
    order: Order,
    start: u32,
    place: Place,
    kept: &[[u8; ENTRY]],
) -> Result<Vec<u8>, Error> {
    let ours = if place.altitude.is_some() { 7 } else { 5 };
    let count = u16::try_from(ours + kept.len()).map_err(|_| Error::Full)?;
    let values = start + 2 + u32::from(count) * 12 + 4;
    let letter = |letter: u8| [letter, 0, 0, 0];
    let south = place.latitude.is_sign_negative();
    let west = place.longitude.is_sign_negative();

    let mut out = order.two(count).to_vec();
    out.extend(order.entry(0, BYTE, 4, [2, 3, 0, 0]));
    out.extend(order.entry(1, ASCII, 2, letter(if south { b'S' } else { b'N' })));
    out.extend(order.entry(2, RATIONAL, 3, order.four(values)));
    out.extend(order.entry(3, ASCII, 2, letter(if west { b'W' } else { b'E' })));
    out.extend(order.entry(4, RATIONAL, 3, order.four(values + 24)));
    if let Some(metres) = place.altitude {
        let below = u8::from(metres.is_sign_negative());
        out.extend(order.entry(5, BYTE, 1, [below, 0, 0, 0]));
        out.extend(order.entry(6, RATIONAL, 1, order.four(values + 48)));
    }
    out.extend(kept.concat());
    out.extend(order.four(0));

    let mut fraction = |over: u32, under: u32| {
        out.extend(order.four(over));
        out.extend(order.four(under));
    };
    for degrees in [place.latitude, place.longitude] {
        // Whole millionths of a second, so nothing rounds up to 60 seconds.
        let total = (degrees.abs() * 3_600_000_000.0).round() as u64;
        fraction((total / 3_600_000_000) as u32, 1);
        fraction((total / 60_000_000 % 60) as u32, 1);
        fraction((total % 60_000_000) as u32, 1_000_000);
    }
    if let Some(metres) = place.altitude {
        fraction((metres.abs() * 100.0).round() as u32, 100);
    }
    Ok(out)
}
