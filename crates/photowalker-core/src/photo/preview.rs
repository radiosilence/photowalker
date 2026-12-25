//! A picture small enough to show in a list, found without developing the
//! photo: every raw kind but Olympus's says where it keeps a JPEG of itself.

use std::{
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

use super::{
    Error,
    read::{Block, Entry, boxes, canon, exif, take},
};

const TURNED: u16 = 0x0112;
const STRIP: (u16, u16) = (0x111, 0x117);
const JPEG: (u16, u16) = (0x201, 0x202);
const BELOW: u16 = 0x14a;
/// Panasonic's own entry for one.
const PANASONIC: u16 = 0x2e;

/// Canon's box in a CR3 for the larger of its two.
const LARGER: [u8; 16] = *b"\xea\xf4\x2b\x5e\x1c\x98\x4b\x88\xb9\xfb\xb7\xdc\x40\x6e\x4d\x16";

/// More directories than any camera writes.
const MOST: usize = 32;

/// A JPEG in a photo's file, which can be the file itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    pub at: Range<u64>,
    /// How it is to be turned, as Exif numbers it: 1, for not at all, to 8.
    pub turned: u8,
}

/// The smallest that is at least `side` pixels along its longer side, or the
/// largest there is. None when the photo has none that a common decoder reads.
pub fn preview(mut photo: impl Read + Seek, side: u32) -> Result<Option<Preview>, Error> {
    let end = photo.seek(SeekFrom::End(0))?;
    let mut found = Found {
        photo: &mut photo,
        end,
        jpegs: Vec::new(),
        turned: 1,
    };
    let head: [u8; 12] = take(found.photo, 0)?;
    if head.starts_with(&[0xff, 0xd8]) {
        found.jpeg(0..end);
    } else if head.starts_with(b"FUJIFILM") {
        let [a, b, c, d, length @ ..] = take::<8>(found.photo, 84)?;
        let start = u64::from(u32::from_be_bytes([a, b, c, d]));
        found.jpeg(start..start + u64::from(u32::from_be_bytes(length)));
    } else if head.ends_with(b"ftypcrx ") {
        found.cr3()?;
    } else if head.starts_with(b"II") || head.starts_with(b"MM") {
        found.tiff(0)?;
    }
    let Found {
        mut jpegs, turned, ..
    } = found;
    jpegs.sort_by_key(|(longest, _)| *longest);
    let enough = jpegs.iter().position(|(longest, _)| *longest >= side);
    let best = enough.or(jpegs.len().checked_sub(1));
    Ok(best.map(|best| Preview {
        at: jpegs.swap_remove(best).1,
        turned,
    }))
}

struct Found<'a, P> {
    photo: &'a mut P,
    end: u64,
    /// The longer side of each, and where it is.
    jpegs: Vec<(u32, Range<u64>)>,
    turned: u8,
}

impl<P: Read + Seek> Found<'_, P> {
    /// One with a header of its own, and the smaller one that can be in it.
    fn jpeg(&mut self, at: Range<u64>) {
        self.add(at.clone());
        if let Ok(Some(base)) = exif(self.photo, at.start) {
            // One with damaged metadata is still a picture.
            let _ = self.tiff(base);
        }
    }

    fn add(&mut self, at: Range<u64>) {
        let at = at.start..at.end.min(self.end);
        if let Ok(Some(longest)) = longest(self.photo, at.start) {
            self.jpegs.push((longest, at));
        }
    }

    /// Looks in every directory. One that is broken costs only what it holds.
    fn tiff(&mut self, base: u64) -> Result<(), Error> {
        let block = Block::open(self.photo, base)?;
        let first = block.start(self.photo)?;
        let mut left = vec![first];
        let mut seen = Vec::new();
        while let Some(at) = left.pop() {
            if at == 0 || seen.contains(&at) || seen.len() >= MOST {
                continue;
            }
            seen.push(at);
            let Ok((entries, next)) = block.directory(self.photo, at) else {
                continue;
            };
            if at == first
                && let Some(entry) = block.entry(&entries, TURNED)
                && let Some(turned @ 1..=8) = block.single(entry)
            {
                self.turned = turned as u8;
            }
            left.push(next);
            left.extend(self.below(&block, &entries));
            for (start, length) in [STRIP, JPEG] {
                let one = |tag| block.single(block.entry(&entries, tag)?);
                if let (Some(start), Some(length)) = (one(start), one(length)) {
                    self.add(base + start..base + start + length);
                }
            }
            if let Some(entry) = block.entry(&entries, PANASONIC) {
                let start = base + u64::from(block.number(entry, 8));
                self.add(start..start + u64::from(block.number(entry, 4)));
            }
        }
        Ok(())
    }

    /// The directories one names as below it.
    fn below(&mut self, block: &Block, entries: &[Entry]) -> Vec<u32> {
        let Some(entry) = block.entry(entries, BELOW) else {
            return Vec::new();
        };
        let (count, value) = (block.number(entry, 4), block.number(entry, 8));
        if count == 1 {
            return vec![value];
        }
        (0..count.min(MOST as u32))
            .map_while(|i| block.pointer(self.photo, value.checked_add(i * 4)?).ok())
            .collect()
    }

    fn cr3(&mut self) -> Result<(), Error> {
        let canon = canon(self.photo)?;
        for (base, _) in boxes(self.photo, canon.clone(), *b"CMT1")? {
            // A CR3 with no first directory is still one with a picture.
            let _ = self.tiff(base);
        }
        let mut held = boxes(self.photo, canon, *b"THMB")?;
        for (start, end) in boxes(self.photo, 0..self.end, *b"uuid")? {
            if take(self.photo, start)? == LARGER {
                // Eight bytes nobody has explained come first.
                held.extend(boxes(self.photo, start + 24..end, *b"PRVW")?);
            }
        }
        for (start, end) in held {
            // Their own headers come first, and differ in length.
            let mut head = Vec::new();
            self.photo.seek(SeekFrom::Start(start))?;
            self.photo.by_ref().take(64).read_to_end(&mut head)?;
            if let Some(at) = head.windows(3).position(|m| m == [0xff, 0xd8, 0xff]) {
                self.add(start + at as u64..end);
            }
        }
        Ok(())
    }
}

/// How long a JPEG's longer side is, if it is of a kind made to be looked at:
/// raw data can be a JPEG too, without loss or with more than eight bits.
fn longest(photo: &mut (impl Read + Seek), start: u64) -> Result<Option<u32>, Error> {
    if take(photo, start)? != [0xff, 0xd8] {
        return Ok(None);
    }
    let mut at = start + 2;
    loop {
        let [mark, kind, high, low] = take(photo, at)?;
        match (mark, kind) {
            (0xff, 0xff) => at += 1,
            (0xff, 0xc0..=0xc2) => {
                let [bits, a, b, c, d] = take(photo, at + 4)?;
                let (height, width) = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
                let whole = bits == 8 && height > 0 && width > 0;
                return Ok(whole.then(|| height.max(width).into()));
            }
            // The other kinds of picture, and the start of one not described.
            (0xff, 0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xda) => return Ok(None),
            (0xff, _) => at += 2 + u64::from(u16::from_be_bytes([high, low])),
            _ => return Err(Error::Damaged),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// As much of a JPEG as says how big it is, and what kind.
    fn jpeg(kind: u8, width: u16, height: u16) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, kind, 0, 9, 8];
        out.extend(height.to_be_bytes());
        out.extend(width.to_be_bytes());
        out.extend([0; 2]);
        out.extend([0xff, 0xd9]);
        out
    }

    /// A TIFF whose first directory is turned and names one below it, which
    /// has a preview of 1600 and raw data; the next has one of 160.
    fn raw() -> (Vec<u8>, [Range<u64>; 2]) {
        let mut file = b"II\x2a\0\x08\0\0\0".to_vec();
        let entry = |tag: u16, value: u32| {
            let mut entry = tag.to_le_bytes().to_vec();
            entry.extend([4, 0, 1, 0, 0, 0]);
            entry.extend(value.to_le_bytes());
            entry
        };
        let mut directory = |entries: &[(u16, u32)], next: u32| {
            file.extend((entries.len() as u16).to_le_bytes());
            for (tag, value) in entries {
                file.extend(entry(*tag, *value));
            }
            file.extend(next.to_le_bytes());
            file.len()
        };
        let (large, small, data) = (
            jpeg(0xc0, 1600, 1067),
            jpeg(0xc0, 120, 160),
            jpeg(0xc3, 6000, 4000),
        );
        // Directories of 2, 4 and 2 entries, at 8, 38 and 92; pictures at 122.
        let length = large.len() as u32;
        let (first, second, third) = (122, 122 + length, 122 + 2 * length);
        directory(&[(TURNED, 6), (BELOW, 38)], 92);
        directory(
            &[
                (STRIP.0, third),
                (STRIP.1, length),
                (JPEG.0, first),
                (JPEG.1, length),
            ],
            0,
        );
        assert_eq!(directory(&[(JPEG.0, second), (JPEG.1, length)], 0), 122);
        file.extend([large, small, data].concat());
        let at = |start: u32| u64::from(start)..u64::from(start + length);
        (file, [at(first), at(second)])
    }

    #[test]
    fn the_smallest_preview_that_is_large_enough_is_chosen() {
        let (file, [large, small]) = raw();
        let at = |side| {
            let found = preview(Cursor::new(&file), side).expect("read");
            let found = found.expect("one");
            assert_eq!(found.turned, 6);
            found.at
        };
        assert_eq!(at(100), small);
        assert_eq!(at(400), large);
        assert_eq!(at(9000), large);
    }

    #[test]
    fn a_jpeg_is_its_own_preview() {
        let file = jpeg(0xc2, 6000, 4000);
        let found = preview(Cursor::new(&file), 400).expect("read");
        let at = 0..file.len() as u64;
        assert_eq!(found, Some(Preview { at, turned: 1 }));
        let raw = jpeg(0xc3, 6000, 4000);
        assert_eq!(preview(Cursor::new(&raw), 400).expect("read"), None);
    }

    #[test]
    fn a_cr3_has_a_large_preview_and_a_small_one() {
        let boxed = |kind: &[u8], body: &[u8]| {
            let length = u32::try_from(body.len() + 8).expect("small").to_be_bytes();
            [&length[..], kind, body].concat()
        };
        let canon = b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
        let small = boxed(b"THMB", &[&[0; 16][..], &jpeg(0xc0, 160, 120)].concat());
        let large = boxed(b"PRVW", &[&[0; 16][..], &jpeg(0xc0, 1620, 1080)].concat());
        let file = [
            boxed(b"ftyp", b"crx \0\0\0\x01"),
            boxed(b"moov", &boxed(b"uuid", &[&canon[..], &small].concat())),
            boxed(b"uuid", &[&LARGER[..], &[0; 8], &large].concat()),
        ]
        .concat();
        let longest = |side| {
            let found = preview(Cursor::new(&file), side)
                .expect("read")
                .expect("one");
            super::longest(&mut Cursor::new(&file), found.at.start).expect("size")
        };
        assert_eq!(longest(100), Some(160));
        assert_eq!(longest(400), Some(1620));
    }

    #[test]
    fn a_file_cut_short_or_that_points_to_itself_is_no_trouble() {
        let (mut file, _) = raw();
        for end in 0..file.len() {
            let _ = preview(Cursor::new(&file[..end]), 400);
        }
        // The last directory names the first as the next.
        file[118] = 8;
        assert!(preview(Cursor::new(&file), 400).expect("read").is_some());
    }
}
