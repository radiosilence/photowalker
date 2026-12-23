//! Tracks kept in files: GPX, TCX and Garmin's FIT, which is what a watch
//! holds and what comes off it over USB.

use std::sync::LazyLock;

use fitparser::{Value, profile::MesgNum};
use jiff::{
    Timestamp,
    tz::{Offset, TimeZone},
};
use roxmltree::{Document, Node};
use tzf_rs::DefaultFinder;

use crate::track::{Place, Track};

/// FIT counts angles in these: half a turn is two to the 31st.
const DEGREES_PER_SEMICIRCLE: f64 = 180.0 / 2_147_483_648.0;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a GPX, TCX or FIT file")]
    Unknown,
    #[error("not readable as XML: {0}")]
    Xml(#[from] roxmltree::Error),
    #[error("not readable as FIT: {0}")]
    Fit(String),
    #[error("it holds no points with a time and a place")]
    Empty,
}

/// The walks in a file, of whichever kind its bytes say it is.
pub fn read(bytes: &[u8]) -> Result<Vec<Track>, Error> {
    let recordings = if bytes.get(8..12) == Some(b".FIT") {
        vec![fit(bytes)?]
    } else {
        xml(std::str::from_utf8(bytes).map_err(|_| Error::Unknown)?)?
    };
    let walks: Vec<_> = join(recordings)
        .into_iter()
        .flat_map(|points| Track::new(points).split())
        .collect();
    if walks.is_empty() {
        return Err(Error::Empty);
    }
    Ok(walks)
}

/// How far ahead of UTC clocks were at a place, at an instant. No track file
/// says so reliably, but every one says where it was.
pub fn offset(place: Place, at: i64) -> Offset {
    static ZONES: LazyLock<DefaultFinder> = LazyLock::new(DefaultFinder::new);
    let name = ZONES.get_tz_name(place.longitude, place.latitude);
    let zone = TimeZone::get(name).unwrap_or(TimeZone::UTC);
    Timestamp::from_millisecond(at).map_or(Offset::UTC, |at| zone.to_offset(at))
}

type Points = Vec<(i64, Place)>;

/// Recordings that follow one another as one, so that a pause between two is
/// treated as it would be within one. Those that overlap, as two people's do,
/// stay apart.
fn join(mut recordings: Vec<Points>) -> Vec<Points> {
    for points in &mut recordings {
        points.sort_by_key(|(at, _)| *at);
    }
    recordings.retain(|points| !points.is_empty());
    recordings.sort_by_key(|points| points[0].0);
    let mut joined: Vec<Points> = Vec::new();
    for points in recordings {
        match joined.last_mut() {
            Some(last) if last.last().is_some_and(|(end, _)| *end <= points[0].0) => {
                last.extend(points);
            }
            _ => joined.push(points),
        }
    }
    joined
}

/// The points of each recording.
fn xml(text: &str) -> Result<Vec<Points>, Error> {
    let document = Document::parse(text)?;
    let (recordings, point): (&[_], fn(Node) -> _) = match document.root_element().tag_name().name()
    {
        "gpx" => (&["trk"], gpx),
        "TrainingCenterDatabase" => (&["Activity", "Course"], tcx),
        _ => return Err(Error::Unknown),
    };
    Ok(document
        .descendants()
        .filter(|node| recordings.contains(&node.tag_name().name()))
        .map(|node| node.descendants().filter_map(point).collect())
        .collect())
}

fn gpx(node: Node) -> Option<(i64, Place)> {
    if node.tag_name().name() != "trkpt" {
        return None;
    }
    let place = Place {
        latitude: node.attribute("lat")?.trim().parse().ok()?,
        longitude: node.attribute("lon")?.trim().parse().ok()?,
        altitude: text(node, "ele").and_then(|metres| metres.parse().ok()),
    };
    Some((time(node, "time")?, place))
}

fn tcx(node: Node) -> Option<(i64, Place)> {
    if node.tag_name().name() != "Trackpoint" {
        return None;
    }
    let position = child(node, "Position")?;
    let place = Place {
        latitude: text(position, "LatitudeDegrees")?.parse().ok()?,
        longitude: text(position, "LongitudeDegrees")?.parse().ok()?,
        altitude: text(node, "AltitudeMeters").and_then(|metres| metres.parse().ok()),
    };
    Some((time(node, "Time")?, place))
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|child| child.tag_name().name() == name)
}

fn text<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(node, name)?.text().map(str::trim)
}

fn time(node: Node, name: &str) -> Option<i64> {
    let at: Timestamp = text(node, name)?.parse().ok()?;
    Some(at.as_millisecond())
}

fn fit(bytes: &[u8]) -> Result<Points, Error> {
    let records = fitparser::from_bytes(bytes).map_err(|error| Error::Fit(error.to_string()))?;
    let point = |record: &fitparser::FitDataRecord| {
        let field = |name: &str| {
            let field = record.fields().iter().find(|field| field.name() == name)?;
            Some(field.value())
        };
        let angle = |name| match field(name)? {
            Value::SInt32(semicircles) => Some(f64::from(*semicircles) * DEGREES_PER_SEMICIRCLE),
            _ => None,
        };
        let Value::Timestamp(at) = field("timestamp")? else {
            return None;
        };
        let place = Place {
            latitude: angle("position_lat")?,
            longitude: angle("position_long")?,
            altitude: ["enhanced_altitude", "altitude"]
                .into_iter()
                .find_map(|name| match field(name)? {
                    Value::Float64(metres) => Some(*metres),
                    _ => None,
                }),
        };
        Some((at.timestamp_millis(), place))
    };
    Ok(records
        .iter()
        .filter(|record| record.kind() == MesgNum::Record)
        .filter_map(point)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(bytes: &[u8]) -> (i64, Place) {
        let mut walks = read(bytes).expect("a track");
        assert_eq!(walks.len(), 1);
        let track = walks.remove(0);
        let (start, end) = track.span().expect("points");
        assert_eq!(start, end);
        (start, track.at(start, 0).expect("the point").0)
    }

    #[test]
    fn a_gpx_point_is_read_and_one_without_a_time_is_not() {
        let gpx = r#"<?xml version="1.0"?>
            <gpx xmlns="http://www.topografix.com/GPX/1/1"><wpt lat="1" lon="1"/><trk><trkseg>
            <trkpt lat="30.05" lon="31.25"><ele>21.5</ele><time>2026-12-15T07:42:01Z</time></trkpt>
            <trkpt lat="30.06" lon="31.25"/></trkseg></trk></gpx>"#;
        let (at, place) = only(gpx.as_bytes());
        assert_eq!(at, 1_797_320_521_000);
        assert_eq!(
            (place.latitude, place.longitude, place.altitude),
            (30.05, 31.25, Some(21.5))
        );
    }

    #[test]
    fn days_and_people_are_kept_apart_and_a_pause_is_not() {
        let trk = |times: &[&str]| {
            let points: String = times
                .iter()
                .map(|time| format!(r#"<trkpt lat="30" lon="31"><ele>NaN</ele><time>2026-12-{time}:00Z</time></trkpt>"#))
                .collect();
            format!("<trk>{points}</trk>")
        };
        let walks = |trks: &[String]| {
            read(format!("<gpx>{}</gpx>", trks.concat()).as_bytes()).expect("walks")
        };
        assert_eq!(walks(&[trk(&["15T07:00", "16T07:00"])]).len(), 2);
        assert_eq!(
            walks(&[
                trk(&["15T07:00", "15T07:30"]),
                trk(&["15T07:10", "15T07:40"])
            ])
            .len(),
            2
        );
        // Two tracks, with forty minutes in one place between them.
        let cafe = walks(&[
            trk(&["15T07:40", "15T07:41"]),
            trk(&["15T06:59", "15T07:00"]),
        ]);
        assert_eq!(cafe.len(), 1);
        let (start, _) = cafe[0].span().expect("points");
        let (place, away) = cafe[0].at(start + 20 * 60_000, 0).expect("the cafe");
        assert_eq!((away, place.altitude), (0, None));
    }

    #[test]
    fn a_tcx_course_is_read() {
        let tcx = "<TrainingCenterDatabase><Courses><Course><Track><Trackpoint>
            <Time>2026-12-15T07:42:01Z</Time><Position><LatitudeDegrees>30.05</LatitudeDegrees>
            <LongitudeDegrees>31.25</LongitudeDegrees></Position></Trackpoint></Track></Course></Courses>
            </TrainingCenterDatabase>";
        assert_eq!(only(tcx.as_bytes()).1.latitude, 30.05);
    }

    #[test]
    fn a_tcx_point_is_read() {
        let tcx = r#"<TrainingCenterDatabase xmlns="http://www.garmin.com/xmlschemas/TrainingCenterDatabase/v2">
            <Activity><Trackpoint><Time>2026-12-15T07:42:01.000Z</Time><Position><LatitudeDegrees>30.05</LatitudeDegrees>
            <LongitudeDegrees>31.25</LongitudeDegrees></Position></Trackpoint></Activity></TrainingCenterDatabase>"#;
        let (at, place) = only(tcx.as_bytes());
        assert_eq!(
            (at, place.latitude, place.altitude),
            (1_797_320_521_000, 30.05, None)
        );
    }

    /// One record, laid out by hand from the FIT protocol: a header, a
    /// definition, its data, and a checksum over the lot.
    fn fit_file() -> Vec<u8> {
        let semicircles = |degrees: f64| ((degrees / DEGREES_PER_SEMICIRCLE) as i32).to_le_bytes();
        let mut data = vec![0x40, 0, 0, 20, 0, 4];
        // timestamp, position_lat, position_long, altitude: number, size, type.
        data.extend([253, 4, 0x86, 0, 4, 0x85, 1, 4, 0x85, 2, 2, 0x84]);
        data.push(0);
        // FIT counts seconds from 1989-12-31.
        data.extend((1_797_320_521_u32 - 631_065_600).to_le_bytes());
        data.extend(semicircles(30.05));
        data.extend(semicircles(31.25));
        // Fifths of a metre above 500 m below the sea.
        data.extend(((21_u16 + 500) * 5).to_le_bytes());
        let mut file = vec![12, 0x20, 0, 0];
        file.extend(u32::try_from(data.len()).expect("small").to_le_bytes());
        file.extend(b".FIT");
        file.extend(data);
        let mut sum = 0_u16;
        for byte in &file {
            sum ^= u16::from(*byte);
            for _ in 0..8 {
                sum = if sum & 1 == 1 {
                    (sum >> 1) ^ 0xA001
                } else {
                    sum >> 1
                };
            }
        }
        file.extend(sum.to_le_bytes());
        file
    }

    #[test]
    fn a_fit_record_is_read() {
        let (at, place) = only(&fit_file());
        assert_eq!(at, 1_797_320_521_000);
        assert!((place.latitude - 30.05).abs() < 1e-6 && (place.longitude - 31.25).abs() < 1e-6);
        assert_eq!(place.altitude, Some(21.0));
    }

    #[test]
    fn what_is_not_a_track_is_refused() {
        assert!(matches!(read(b"<html/>"), Err(Error::Unknown)));
        assert!(matches!(read(b"\xff\xd8\xff"), Err(Error::Unknown)));
        assert!(matches!(read(b"<gpx/>"), Err(Error::Empty)));
        assert!(read(&fit_file()[..30]).is_err());
    }

    #[test]
    fn a_place_knows_its_offset_and_when_it_changes() {
        let at = |text: &str| text.parse::<Timestamp>().expect("time").as_millisecond();
        let place = |latitude, longitude| Place {
            latitude,
            longitude,
            altitude: None,
        };
        let hours = |place, time| offset(place, at(time)).seconds() / 3600;
        assert_eq!(hours(place(30.05, 31.25), "2026-12-15T08:00:00Z"), 2);
        assert_eq!(hours(place(51.43, -0.01), "2026-12-15T08:00:00Z"), 0);
        assert_eq!(hours(place(51.43, -0.01), "2026-07-15T08:00:00Z"), 1);
    }
}
