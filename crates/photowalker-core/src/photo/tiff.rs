//! Putting a place into a TIFF, which is what a DNG is and what a JPEG's
//! metadata is.
//!
//! A TIFF is a directory of entries that point into the file by position. So
//! the place, and a new copy of the first directory that points to it, go
//! where nothing else is, and the header is pointed at the copy. All else
//! stays where it is.

use std::io::{Cursor, Read, Seek, SeekFrom};

use super::{
    Error,
    read::{Block, Entry, take},
    sidecar,
};
use crate::track::Place;

const GPS: u16 = 0x8825;
const XMP: u16 = 700;
/// The entries that point to another directory: Exif, GPS, and Exif's own for
/// what other programs may rely on.
const DIRECTORIES: [u16; 3] = [0x8769, GPS, 0xa005];
/// The pairs that say where a small copy of the picture is, and its length.
const PICTURES: [(u16, u16); 2] = [(0x201, 0x202), (0x111, 0x117)];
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

/// What a new place needs to know of a TIFF.
pub struct Tiff {
    block: Block,
    first: Vec<Entry>,
    next: u32,
    /// The entries of its old GPS directory that stay true.
    kept: Vec<Entry>,
}

impl Tiff {
    pub fn read(photo: &mut (impl Read + Seek)) -> Result<Self, Error> {
        let block = Block::open(photo, 0)?;
        // 43 is BigTIFF, whose directories are another shape.
        if block.order.read_two(&take::<2>(photo, 2)?, 0) != Some(42) {
            return Err(Error::Damaged);
        }
        let (first, next) = block.first(photo)?;
        if let Some(entry) = block.entry(&first, XMP) {
            let mut packet = Vec::new();
            photo.seek(SeekFrom::Start(block.number(entry, 8).into()))?;
            let length = block.number(entry, 4).into();
            photo.by_ref().take(length).read_to_end(&mut packet)?;
            if sidecar::has_place(&packet) {
                return Err(Error::InXmp);
            }
        }
        let mut kept = block.below(photo, &first, GPS).unwrap_or_default();
        kept.retain(|entry| FACING.contains(&block.tag(entry)));
        Ok(Self {
            block,
            first,
            next,
            kept,
        })
    }

    /// The place and a new first directory, to stand at `at`, and what the
    /// header must then say. The values of the old directory's entries stay
    /// where they are, so the entries can be copied.
    pub fn addition(&self, at: u64, place: Place) -> Result<(Vec<u8>, [u8; 4]), Error> {
        let order = self.block.order;
        let gps = u32::try_from(at).map_err(|_| Error::Full)?;
        let mut out = gps_directory(order, gps, place, &self.kept)?;
        let first = u32::try_from(at + out.len() as u64).map_err(|_| Error::Full)?;

        let mut entries = self.first.clone();
        entries.retain(|entry| self.block.tag(entry) != GPS);
        // Readers may search the entries, so it goes in order. The rest stay as
        // the camera had them: a reader can forgive a damaged entry in its
        // place, and give up on a directory that starts with one.
        let after = |entry: &Entry| self.block.tag(entry) > GPS;
        let at = entries.iter().position(after).unwrap_or(entries.len());
        entries.insert(at, order.entry(GPS, LONG, 1, order.four(gps)));
        let count = u16::try_from(entries.len()).map_err(|_| Error::Full)?;
        out.extend(order.two(count));
        out.extend(entries.concat());
        out.extend(order.four(self.next));
        Ok((out, order.four(first)))
    }

    /// Where the filler at the end of a JPEG's metadata starts, if it has any.
    ///
    /// Some cameras make their metadata as long as a JPEG allows whatever is
    /// in it, Nikon's with zeros and Fujifilm's with a count that starts again
    /// every 256 bytes. It is filler only if it repeats like that and lies
    /// past everything the directories point to, but for places of ours that
    /// were never pointed to, because the run that wrote them was stopped.
    pub fn filler(&self, file: &[u8]) -> Option<usize> {
        let mut photo = Cursor::new(file);
        let block = &self.block;
        let mut end = 0;
        let mut left = vec![(block.start(&mut photo).ok()?, true)];
        let mut seen = Vec::new();
        while let Some((at, chained)) = left.pop() {
            if seen.contains(&at) {
                return None;
            }
            seen.push(at);
            let (entries, next) = block.directory(&mut photo, at).ok()?;
            end = end.max(u64::from(at) + 2 + (entries.len() * ENTRY) as u64 + 4);
            if chained && next != 0 {
                left.push((next, true));
            }
            for entry in &entries {
                let length = block.length(entry)?;
                let value = block.number(entry, 8);
                if length > 4 {
                    end = end.max(u64::from(value) + length);
                }
                if DIRECTORIES.contains(&block.tag(entry)) {
                    left.push((value, false));
                }
            }
            for (start, length) in PICTURES {
                if let Some(start) = block.entry(&entries, start)
                    && let Some(length) = block.entry(&entries, length)
                {
                    end = end.max(block.single(start)? + block.single(length)?);
                }
            }
        }
        let mut end = usize::try_from(end).ok()?.next_multiple_of(2);
        let ours = [Some(0.0), None].map(|altitude| Place {
            latitude: 0.0,
            longitude: 0.0,
            altitude,
        });
        let ours = [
            self.addition(0, ours[0]).ok()?.0,
            self.addition(0, ours[1]).ok()?.0,
        ];
        // Alike whatever the place: how many entries, and the first of them.
        let abandoned = |at: usize| {
            let there = file.get(at..)?;
            let same = |ours: &&Vec<u8>| there.starts_with(&ours[..2 + ENTRY]);
            ours.iter().find(same).map(Vec::len)
        };
        while let Some(length) = abandoned(end) {
            end += length;
        }
        let tail = file.get(end..)?;
        let again = tail.get(256..)?;
        (again.len() >= 256 && again.iter().zip(tail).all(|(a, b)| a == b)).then_some(end)
    }
}

/// The GPS directory to stand at `start`, followed by the values that do not
/// fit in its entries.
fn gps_directory(order: Order, start: u32, place: Place, kept: &[Entry]) -> Result<Vec<u8>, Error> {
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
