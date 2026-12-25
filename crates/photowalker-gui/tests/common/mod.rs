//! Photos and walks to try the app on, made up.

use std::{fs, path::Path};

use image::{Rgb, RgbImage, codecs::jpeg::JpegEncoder};

/// A photo a camera could have taken: `zone` is what newer ones record.
pub struct Shot<'a> {
    pub name: &'a str,
    pub camera: &'a str,
    pub wall: &'a str,
    pub zone: Option<&'a str>,
}

pub fn photo(folder: &Path, shot: &Shot) {
    let seed = shot.name.bytes().map(u32::from).sum::<u32>();
    let hill = |x: u32, s: u32| {
        let x = f64::from(x) / 90.0 + f64::from(s);
        ((x.sin() + (x * 0.37).cos()) * 40.0) as i64
    };
    // A sky over two hills, in colours of its own.
    let picture = RgbImage::from_fn(900, 600, |x, y| {
        let (far, near) = (300 + hill(x, seed), 430 + hill(x * 2, seed + 3));
        let shade = |base: [u32; 3]| Rgb(base.map(|c| (c + seed * 7 % 60).min(255) as u8));
        match i64::from(y) {
            y if y > near => shade([40, 70, 40]),
            y if y > far => shade([80, 110, 100]),
            _ => shade([120 + y / 6, 150 + y / 8, 190]),
        }
    });
    let mut jpeg = Vec::new();
    let encoder = JpegEncoder::new(&mut jpeg);
    picture.write_with_encoder(encoder).expect("a picture");
    let mut segment = b"Exif\0\0".to_vec();
    segment.extend(exif(shot));
    let length = u16::try_from(segment.len() + 2).expect("a short header");
    let mut whole = vec![0xff, 0xd8, 0xff, 0xe1];
    whole.extend(length.to_be_bytes());
    whole.extend(segment);
    whole.extend(&jpeg[2..]);
    fs::write(folder.join(shot.name), whole).expect("a photo");
}

fn exif(shot: &Shot) -> Vec<u8> {
    let text = |text: &str| [text.as_bytes(), b"\0"].concat();
    let taken: Vec<_> = [
        Some((0x9003_u16, text(shot.wall))),
        shot.zone.map(|zone| (0x9011, text(zone))),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    // The first directory: the camera, and where the second is.
    let camera = text(shot.camera);
    let camera_at = 8 + 2 + 2 * 12 + 4;
    let second = camera_at + camera.len();
    let entry = |out: &mut Vec<u8>, tag: u16, kind: u16, count: usize, value: usize| {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend((count as u32).to_le_bytes());
        out.extend((value as u32).to_le_bytes());
    };
    out.extend(2_u16.to_le_bytes());
    entry(&mut out, 0x0110, 2, camera.len(), camera_at);
    entry(&mut out, 0x8769, 4, 1, second);
    out.extend([0; 4]);
    out.extend(&camera);
    let mut at = second + 2 + taken.len() * 12 + 4;
    out.extend((taken.len() as u16).to_le_bytes());
    for (tag, text) in &taken {
        entry(&mut out, *tag, 2, text.len(), at);
        at += text.len();
    }
    out.extend([0; 4]);
    out.extend(taken.into_iter().flat_map(|(_, text)| text));
    out
}

/// A walk's points: seconds from its start, and where.
pub fn points(minutes: u32, from: (f64, f64)) -> Vec<(u32, f64, f64)> {
    (0..=minutes * 2)
        .map(|half| {
            let gone = f64::from(half) / 2.0;
            let wander = (gone / 9.0).sin() * 0.002;
            (half * 30, from.0 + gone * 0.0004, from.1 + wander)
        })
        .collect()
}

/// A walk as a GPX file, from `start` in UTC.
#[allow(dead_code)] // The example draws walks from Strava alone.
pub fn gpx(start: &str, points: &[(u32, f64, f64)]) -> String {
    let start: jiff::Timestamp = start.parse().expect("a time");
    let mut out = String::from(
        r#"<?xml version="1.0"?><gpx version="1.1" creator="tests" xmlns="http://www.topografix.com/GPX/1/1"><trk><name>Walk</name><trkseg>"#,
    );
    for (seconds, latitude, longitude) in points {
        let at = start + jiff::SignedDuration::from_secs(i64::from(*seconds));
        out += &format!(
            r#"<trkpt lat="{latitude}" lon="{longitude}"><ele>20</ele><time>{at}</time></trkpt>"#
        );
    }
    out + "</trkseg></trk></gpx>"
}
