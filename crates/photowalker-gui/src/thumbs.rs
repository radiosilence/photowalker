//! Each photo as a small square, from the JPEG a camera leaves in its file.

use std::{
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use ::image::{DynamicImage, GrayImage, RgbImage, RgbaImage, imageops, metadata::Orientation};
use jpeg_decoder::{Decoder, PixelFormat};
use koan_kit::app::*;
use photowalker_core::photo;

use crate::{
    pictures::{Pictures, render},
    work::crunch,
};

/// The side of one, for a tile of 170 points on a screen of two pixels each.
const SIDE: u32 = 340;

/// The largest JPEG to read: several times what any camera makes.
const LARGEST: u64 = 256 << 20;

/// About two hundred of them.
const MOST: usize = 96 << 20;

pub type Thumbs = Pictures<PathBuf>;

pub fn thumbs(cx: &mut App) -> Entity<Thumbs> {
    let at_once = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2));
    cx.new(|_| {
        Pictures::new(at_once, MOST, |path: &PathBuf| {
            let path = path.clone();
            let made = crunch(move || Some(render(thumbnail(&path)?)));
            Box::pin(async move { made.await.flatten() })
        })
    })
}

fn thumbnail(path: &Path) -> Option<RgbaImage> {
    let mut file = File::open(path).ok()?;
    let found = photo::preview(BufReader::new(&file), SIDE).ok()??;
    let length = found.at.end.checked_sub(found.at.start)?;
    if length > LARGEST {
        return None;
    }
    let mut jpeg = Vec::new();
    file.seek(SeekFrom::Start(found.at.start)).ok()?;
    file.take(length).read_to_end(&mut jpeg).ok()?;
    square(&jpeg, found.turned)
}

/// The middle of a JPEG, `SIDE` across and the right way up.
fn square(jpeg: &[u8], turned: u8) -> Option<RgbaImage> {
    let mut decoder = Decoder::new(jpeg);
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    // Decoded at an eighth, a quarter or a half where that is enough. It is
    // asked for by the longer side, and what is needed is the shorter.
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    let scaled = |side: u32| (side * SIDE / width.min(height).max(1)).min(side) as u16;
    decoder.scale(scaled(width), scaled(height)).ok()?;
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    let picture = match info.pixel_format {
        PixelFormat::RGB24 => DynamicImage::from(RgbImage::from_raw(width, height, pixels)?),
        PixelFormat::L8 => DynamicImage::from(GrayImage::from_raw(width, height, pixels)?),
        PixelFormat::L16 | PixelFormat::CMYK32 => return None,
    };
    let side = width.min(height);
    let mut middle = picture.crop_imm((width - side) / 2, (height - side) / 2, side, side);
    if side > SIDE {
        middle = DynamicImage::from(imageops::thumbnail(&middle, SIDE, SIDE));
    }
    middle.apply_orientation(Orientation::from_exif(turned)?);
    Some(middle.into_rgba8())
}

#[cfg(test)]
mod tests {
    use ::image::codecs::jpeg::JpegEncoder;

    use super::*;

    /// Red in its left half and blue in its right.
    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let picture = RgbImage::from_fn(width, height, |x, _| {
            ::image::Rgb(if x < width / 2 {
                [255, 0, 0]
            } else {
                [0, 0, 255]
            })
        });
        let mut out = Vec::new();
        picture
            .write_with_encoder(JpegEncoder::new(&mut out))
            .expect("jpeg");
        out
    }

    #[test]
    fn a_photo_is_cut_square_made_small_and_turned() {
        let picture = square(&jpeg(3000, 2000), 1).expect("picture");
        assert_eq!(picture.dimensions(), (SIDE, SIDE));
        assert!(picture.get_pixel(10, SIDE / 2).0[0] > 200);
        // Turned a quarter clockwise, its left is at the top.
        let turned = square(&jpeg(3000, 2000), 6).expect("picture");
        assert!(turned.get_pixel(SIDE / 2, 10).0[0] > 200);
        assert!(turned.get_pixel(SIDE / 2, SIDE - 10).0[2] > 200);
    }

    #[test]
    fn a_picture_too_small_is_left_as_it_is_and_what_is_none_has_none() {
        let small = square(&jpeg(160, 120), 1).expect("picture");
        assert_eq!(small.dimensions(), (120, 120));
        assert!(square(b"not a picture", 1).is_none());
        assert!(thumbnail(Path::new("/nowhere/at/all.jpg")).is_none());
    }
}
