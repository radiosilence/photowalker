//! Small maps of where photos were taken, from OpenStreetMap, whose terms ask
//! that what is fetched is kept a week, that no more than a few pieces are
//! asked for at once, and that it is credited wherever it is shown:
//! <https://operations.osmfoundation.org/policies/tiles/>.
//!
//! The server learns roughly where the photos were taken, so nothing is
//! fetched until the user has been told and has agreed.

use std::{
    f64::consts::PI,
    fs, io,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, SystemTime},
};

use anyhow::Result;
use koan_kit::{
    app::*,
    // A map is pieces laid out by the pixel, cut off at its edge; the kit has
    // no part that does that.
    raw::{ImageSource, img, px},
    theme::Look,
};
use photowalker_core::track::Place;

use crate::{
    pictures::{Picture, Pictures, render},
    prefs::{self, Prefs},
    work::off,
};

pub const CREDIT: &str = "© OpenStreetMap contributors";
pub const CREDIT_PAGE: &str = "https://www.openstreetmap.org/copyright";

/// Streets have names at it, and a walk is only a few pieces long.
const ZOOM: u8 = 15;

/// How large a piece is drawn: 256 pixels, at two to a point.
const PIECE: f32 = 128.0;

const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const FORGOTTEN: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// A hundred and more pieces.
const MOST: usize = 32 << 20;

/// A piece's column and row at `ZOOM`.
pub type Piece = (u32, u32);
pub type Maps = Pictures<Piece>;

pub fn maps(cx: &mut App) -> Entity<Maps> {
    drop(off(prune));
    cx.new(|_| {
        Pictures::new(2, MOST, |piece: &Piece| {
            let piece = *piece;
            let made = off(move || {
                let png = ::image::load_from_memory(&read(piece).ok()?).ok()?;
                Some(render(png.into_rgba8()))
            });
            Box::pin(async move { made.await.flatten() })
        })
    })
}

fn folder() -> PathBuf {
    prefs::cache().join("maps")
}

/// Takes away pieces nobody has looked at for a month.
fn prune() {
    for entry in fs::read_dir(folder()).into_iter().flatten().flatten() {
        let age = entry.metadata().and_then(|about| about.modified());
        if age.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > FORGOTTEN)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// A piece from the disk, or from the server when that is a week old or more.
/// An old one is better than none.
fn read((x, y): Piece) -> Result<Vec<u8>> {
    let file = folder().join(format!("{ZOOM}-{x}-{y}.png"));
    let age = fs::metadata(&file).and_then(|about| about.modified());
    let fresh = age.is_ok_and(|at| {
        SystemTime::now()
            .duration_since(at)
            .is_ok_and(|age| age < KEPT)
    });
    if fresh {
        return Ok(fs::read(&file)?);
    }
    let fetched = || -> Result<Vec<u8>> {
        let png = fetch(&format!("{ZOOM}/{x}/{y}.png"))?;
        fs::create_dir_all(folder())?;
        let mut draft = tempfile::NamedTempFile::new_in(folder())?;
        io::Write::write_all(&mut draft, &png)?;
        draft.persist(&file)?;
        Ok(png)
    };
    fetched().or_else(|error| fs::read(&file).map_err(|_| error))
}

fn fetch(piece: &str) -> Result<Vec<u8>> {
    static CLIENT: OnceLock<reqwest::Result<reqwest::blocking::Client>> = OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(20))
            .user_agent(concat!("photowalker/", env!("CARGO_PKG_VERSION")))
            .build()
    });
    let client = client
        .as_ref()
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    // Tests point this at a server of their own.
    let server = std::env::var("PHOTOWALKER_MAPS");
    let server = server
        .as_deref()
        .unwrap_or("https://tile.openstreetmap.org");
    let answer = client.get(format!("{server}/{piece}")).send()?;
    Ok(answer.error_for_status()?.bytes()?.to_vec())
}

/// How many pieces from the left and the top of the world a place is.
fn position(place: Place) -> (f64, f64) {
    let across = f64::from(1_u32 << ZOOM);
    // The map stops short of the poles.
    let latitude = place.latitude.clamp(-85.05, 85.05).to_radians();
    let x = (place.longitude + 180.0) / 360.0 * across;
    let y = (1.0 - latitude.tan().asinh() / PI) / 2.0 * across;
    (x, y)
}

/// The pieces a square map of `side` points needs with `place` at its middle,
/// and where each goes in it.
fn pieces(place: Place, side: f32) -> Vec<(Piece, f32, f32)> {
    let (x, y) = position(place);
    let across = 1_i64 << ZOOM;
    let half = f64::from(side / PIECE) / 2.0;
    let span = |at: f64| (at - half).floor() as i64..=(at + half).floor() as i64;
    let offset = |piece: i64, at: f64| ((piece as f64 - at + half) * f64::from(PIECE)) as f32;
    let mut all = Vec::new();
    for row in span(y).filter(|row| (0..across).contains(row)) {
        for column in span(x) {
            // Past the edge of the world is its other side.
            let piece = (column.rem_euclid(across) as u32, row as u32);
            all.push((piece, offset(column, x), offset(row, y)));
        }
    }
    all
}

/// A square map with a pin on `place`; the pin alone when maps are off.
pub fn small(maps: &Entity<Maps>, place: Place, side: f32, look: &Look, cx: &mut App) -> Div {
    let mut map = div()
        .relative()
        .size(px(side))
        .overflow_hidden()
        .bg(look.palette.surface.hsla());
    if cx.global::<Prefs>().maps {
        for (piece, left, top) in pieces(place, side) {
            if let Picture::Here(image) = Pictures::get(maps, &piece, cx) {
                map = map.child(
                    img(ImageSource::Render(image))
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .size(px(PIECE)),
                );
            }
        }
    }
    let pin = 10.0;
    map.child(
        div()
            .absolute()
            .left(px((side - pin) / 2.0))
            .top(px((side - pin) / 2.0))
            .size(px(pin))
            .bg(look.accent.hsla())
            .border_2()
            .border_color(look.palette.bg.hsla()),
    )
}

/// The same place on maps with more to them, by name.
pub fn elsewhere(place: Place) -> [(&'static str, String); 3] {
    let Place {
        latitude,
        longitude,
        ..
    } = place;
    let at = format!("{latitude:.6},{longitude:.6}");
    [
        (
            "Apple Maps",
            format!("https://maps.apple.com/?ll={at}&q={at}"),
        ),
        (
            "Google Maps",
            format!("https://www.google.com/maps/search/?api=1&query={at}"),
        ),
        (
            "OpenStreetMap",
            format!(
                "https://www.openstreetmap.org/?mlat={latitude:.6}&mlon={longitude:.6}#map=17/{latitude:.6}/{longitude:.6}"
            ),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(latitude: f64, longitude: f64) -> Place {
        Place {
            latitude,
            longitude,
            altitude: None,
        }
    }

    #[test]
    fn a_place_is_on_the_piece_openstreetmap_says() {
        // Its own example of the arithmetic, for a school in Tokyo.
        let (x, y) = position(place(35.6590699, 139.7006793));
        assert_eq!((x * 8.0) as u32, 232_798);
        assert_eq!((y * 8.0) as u32, 103_246);
    }

    #[test]
    fn a_map_is_covered_whole_with_its_place_in_the_middle() {
        for at in [
            place(51.4778, -0.0015),
            place(-33.8568, 151.2153),
            place(0.0, 180.0),
            place(16.5, -179.9999),
        ] {
            let (x, y) = position(at);
            let found = pieces(at, 72.0);
            let covers = |px: f32, py: f32| {
                let on = |start: f32, at: f32| (start..start + PIECE).contains(&at);
                found
                    .iter()
                    .filter(|(_, l, t)| on(*l, px) && on(*t, py))
                    .count()
            };
            for (px, py) in [
                (0.0, 0.0),
                (71.9, 0.0),
                (0.0, 71.9),
                (71.9, 71.9),
                (36.0, 36.0),
            ] {
                assert_eq!(covers(px, py), 1, "{at:?} at {px}, {py}");
            }
            // The middle is where the place is on its own piece.
            let own = (x.rem_euclid(32_768.0) as u32, y as u32);
            let (_, left, top) = found.iter().find(|(piece, ..)| *piece == own).expect("own");
            let within = |at: f64| (at.fract() * f64::from(PIECE)) as f32;
            assert!((left + within(x) - 36.0).abs() < 0.1, "{at:?}");
            assert!((top + within(y) - 36.0).abs() < 0.1, "{at:?}");
        }
    }

    #[test]
    fn a_link_holds_the_place_whichever_side_of_nought_it_is() {
        for (_, link) in elsewhere(place(-33.8567844, -0.0015)) {
            assert!(
                link.contains("-33.856784") && link.contains("-0.001500"),
                "{link}"
            );
        }
    }
}
