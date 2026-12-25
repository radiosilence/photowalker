//! XMP sidecars: the file beside a raw one in which Lightroom, and most other
//! editors, keep what they know about it. One can hold hours of someone's
//! edits, so the text is changed only where the place goes.

use std::{fmt::Write, ops::Range};

use roxmltree::{Document, Node};

use super::{Error, Taken};
use crate::{clock, track::Place};

const EXIF: &str = "http://ns.adobe.com/exif/1.0/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// Which way the camera faced, and by which north: all that a new place leaves
/// true. The rest, such as the map datum, tells of how the old one was found.
const FACING: &str = "GPSImgDirection";

const EMPTY: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 </rdf:RDF>
</x:xmpmeta>
"#;

/// Whether some XMP, as bytes, holds the photo's place. What cannot be read is
/// said to if it mentions one, so that nothing is written over it.
pub fn has_place(xmp: &[u8]) -> bool {
    let text = String::from_utf8_lossy(xmp);
    let text = text.trim_matches(['\0', '\u{feff}']);
    match Document::parse(text) {
        Ok(document) => property(&document, "GPSLatitude").is_some(),
        Err(_) => text.contains("GPSLatitude"),
    }
}

/// What a sidecar says of when and where its photo was taken. Lightroom keeps
/// a corrected capture time here, since it does not write to a raw file.
///
/// A zone after the time may be the computer's, so it is not passed on, and a
/// time without seconds says less than the photo does.
pub fn read(xmp: &str) -> Taken {
    let Ok(document) = Document::parse(xmp) else {
        return Taken::default();
    };
    Taken {
        wall: property(&document, "DateTimeOriginal")
            .filter(|time| time.len() >= "2026-01-01T00:00:00".len())
            .and_then(|time| clock::wall(&time)),
        offset: None,
        camera: None,
        located: has_place(xmp.as_bytes()),
        place: place(&document),
    }
}

/// The place some XMP holds, when it can be read.
fn place(document: &Document) -> Option<Place> {
    let angle = |name| degrees(&property(document, name)?);
    let below = property(document, "GPSAltitudeRef").is_some_and(|side| side == "1");
    let altitude = property(document, "GPSAltitude").and_then(|metres| {
        let (over, under) = metres.split_once('/').unwrap_or((&metres, "1"));
        let metres = over.parse::<f64>().ok()? / under.parse::<f64>().ok()?;
        Some(if below { -metres } else { metres })
    });
    Place::new(angle("GPSLatitude")?, angle("GPSLongitude")?, altitude)
}

/// `33,30.5S` or `33,30,30S`: degrees, minutes, perhaps seconds, and a side.
fn degrees(text: &str) -> Option<f64> {
    let side = text.chars().next_back()?;
    let mut total = 0.0;
    let mut size = 1.0;
    for part in text.strip_suffix(side)?.split(',') {
        total += part.trim().parse::<f64>().ok()? / size;
        size *= 60.0;
    }
    match side {
        'N' | 'E' => Some(total),
        'S' | 'W' => Some(-total),
        _ => None,
    }
}

/// The nodes that describe the photo itself. Others, deeper, describe what is
/// in it, such as the places IPTC lets someone list, each with a latitude.
fn descriptions<'a, 'i>(document: &'a Document<'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    document
        .descendants()
        .filter(|node| node.has_tag_name((RDF, "RDF")))
        .flat_map(|rdf| rdf.children())
        .filter(|node| node.has_tag_name((RDF, "Description")))
}

/// An Exif property of the photo, which XMP writes as an attribute or an
/// element.
fn property(document: &Document, name: &str) -> Option<String> {
    descriptions(document).find_map(|node| {
        let element = || {
            node.children()
                .find(|child| child.has_tag_name((EXIF, name)))
        };
        let text = node.attribute((EXIF, name)).or_else(|| element()?.text());
        text.map(|text| text.trim().to_owned())
    })
}

/// The sidecar with the place in it, in place of any it had. `xmp` is None
/// when there is no sidecar yet.
pub fn with_place(xmp: Option<&str>, place: Place) -> Result<String, Error> {
    let xmp = xmp.unwrap_or(EMPTY);
    let document = Document::parse(xmp).map_err(|_| Error::Sidecar)?;
    let mut blocks = document
        .descendants()
        .filter(|node| node.has_tag_name((RDF, "RDF")));
    // XMP has one. With two there is no telling which a reader goes by.
    let (Some(rdf), None) = (blocks.next(), blocks.next()) else {
        return Err(Error::Sidecar);
    };
    let end = xmp[rdf.range()].rfind("</").ok_or(Error::Sidecar)? + rdf.range().start;

    let mut out = xmp.to_owned();
    out.insert_str(end, &description(place));
    // From the end back, so each range still holds; all are before `end`.
    let mut old: Vec<_> = descriptions(&document).flat_map(places).collect();
    old.sort_by_key(|range| range.start);
    for range in old.into_iter().rev() {
        out.replace_range(range, "");
    }
    Ok(out)
}

/// Where a description's place is, as attributes and as elements.
fn places<'a>(node: Node<'a, '_>) -> Vec<Range<usize>> {
    let ours = |namespace: Option<&str>, name: &str| {
        namespace == Some(EXIF) && name.starts_with("GPS") && !name.starts_with(FACING)
    };
    let attributes = node
        .attributes()
        .filter(|attribute| ours(attribute.namespace(), attribute.name()))
        .map(|attribute| attribute.range());
    let elements = node
        .children()
        .filter(|child| ours(child.tag_name().namespace(), child.tag_name().name()))
        .map(|child| child.range());
    attributes.chain(elements).collect()
}

fn description(place: Place) -> String {
    // Degrees, then minutes with a decimal part, then the hemisphere.
    let angle = |degrees: f64, plus: char, minus: char| {
        let total = (degrees.abs() * 60_000_000.0).round() as u64;
        let (whole, minutes) = (total / 60_000_000, total % 60_000_000);
        let side = if degrees.is_sign_negative() {
            minus
        } else {
            plus
        };
        format!(
            "{whole},{}.{:06}{side}",
            minutes / 1_000_000,
            minutes % 1_000_000
        )
    };
    let mut text = format!(
        "<rdf:Description xmlns:rdf=\"{RDF}\" rdf:about=\"\" xmlns:exif=\"{EXIF}\" exif:GPSVersionID=\"2.3.0.0\" exif:GPSLatitude=\"{}\" exif:GPSLongitude=\"{}\"",
        angle(place.latitude, 'N', 'S'),
        angle(place.longitude, 'E', 'W'),
    );
    if let Some(metres) = place.altitude {
        let _ = write!(
            text,
            " exif:GPSAltitude=\"{}/100\" exif:GPSAltitudeRef=\"{}\"",
            (metres.abs() * 100.0).round(),
            u8::from(metres.is_sign_negative())
        );
    }
    text + "/>\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: Place = Place {
        latitude: -33.5,
        longitude: 151.25,
        altitude: Some(12.5),
    };

    /// As Lightroom writes one, with an edit and a place of its own.
    const EDITED: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmlns:exif="http://ns.adobe.com/exif/1.0/"
   crs:Exposure2012="+0.35"
   exif:GPSLatitude="1,0.0N"
   exif:GPSLongitude="1,0.0E">
   <exif:GPSAltitude>5/1</exif:GPSAltitude>
   <exif:ExposureTime>1/250</exif:ExposureTime>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

    fn values(xmp: &str, name: &str) -> Vec<String> {
        let document = Document::parse(xmp).expect("still XML");
        document
            .descendants()
            .flat_map(|node| {
                let attribute = node.attribute((EXIF, name));
                let element = node
                    .has_tag_name((EXIF, name))
                    .then(|| node.text())
                    .flatten();
                attribute
                    .into_iter()
                    .chain(element)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn a_new_sidecar_holds_the_place() {
        let xmp = with_place(None, HERE).expect("sidecar");
        assert_eq!(values(&xmp, "GPSLatitude"), ["33,30.000000S"]);
        assert_eq!(values(&xmp, "GPSLongitude"), ["151,15.000000E"]);
        assert_eq!(values(&xmp, "GPSAltitude"), ["1250/100"]);
        assert!(has_place(xmp.as_bytes()));
        assert_eq!(read(&xmp).place, Some(HERE));
    }

    #[test]
    fn a_place_is_read_with_seconds_and_without_and_a_broken_one_is_still_there() {
        let taken = |latitude| read(&EDITED.replace("1,0.0N", latitude));
        let latitude = |text| taken(text).place.map(|place| place.latitude);
        assert_eq!(latitude("30,30.0S"), Some(-30.5));
        assert_eq!(latitude("30,29,60N"), Some(30.5));
        assert_eq!(taken("30,30.0S").place.and_then(|p| p.altitude), Some(5.0));
        for broken in ["30,30.0", "north", "99,0.0N"] {
            assert_eq!(latitude(broken), None, "{broken}");
            assert!(taken(broken).located, "{broken}");
        }
    }

    #[test]
    fn a_place_replaces_the_old_one_and_leaves_every_edit() {
        let xmp = with_place(Some(EDITED), HERE).expect("sidecar");
        assert_eq!(values(&xmp, "GPSLatitude"), ["33,30.000000S"]);
        assert_eq!(values(&xmp, "GPSAltitude"), ["1250/100"]);
        assert_eq!(values(&xmp, "ExposureTime"), ["1/250"]);
        assert!(xmp.contains(r#"crs:Exposure2012="+0.35""#));
        assert!(xmp.starts_with("<?xpacket begin") && xmp.ends_with(r#"<?xpacket end="w"?>"#));
    }

    #[test]
    fn only_the_photos_own_place_is_looked_at_and_replaced() {
        let listed = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description rdf:about="" xmlns:exif="http://ns.adobe.com/exif/1.0/"
              xmlns:Iptc4xmpExt="http://iptc.org/std/Iptc4xmpExt/2008-02-29/"
              exif:GPSImgDirection="90/1" exif:GPSMapDatum="TOKYO" exif:DateTimeOriginal="2026-12-15T10:52:30.12+02:00">
            <Iptc4xmpExt:LocationShown><rdf:Bag><rdf:li><rdf:Description
              Iptc4xmpExt:City="Giza" exif:GPSLatitude="29,58.75N"/></rdf:li></rdf:Bag></Iptc4xmpExt:LocationShown>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let taken = read(listed);
        assert!(!taken.located);
        assert_eq!(taken.offset, None);
        assert_eq!(taken.wall, "2026-12-15T10:52:30.12".parse().ok());
        let xmp = with_place(Some(listed), HERE).expect("sidecar");
        assert_eq!(values(&xmp, "GPSLatitude"), ["29,58.75N", "33,30.000000S"]);
        assert_eq!(values(&xmp, "GPSImgDirection"), ["90/1"]);
        assert!(values(&xmp, "GPSMapDatum").is_empty());
        assert!(read(&xmp).located);
    }

    #[test]
    fn a_time_less_exact_than_the_photos_is_not_taken() {
        for time in ["2026-12-15", "2026-12-15T09:42"] {
            let xmp = EDITED.replace(
                "crs:Exposure2012",
                &format!("exif:DateTimeOriginal=\"{time}\" crs:Exposure2012"),
            );
            assert_eq!(read(&xmp).wall, None);
        }
    }

    #[test]
    fn what_is_not_xmp_is_refused() {
        for text in [
            "",
            "<a/>",
            "not xml",
            "<a",
            r#"<a xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><r:RDF></r:RDF><r:RDF></r:RDF></a>"#,
            r#"<r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"/>"#,
        ] {
            assert!(
                matches!(with_place(Some(text), HERE), Err(Error::Sidecar)),
                "{text}"
            );
        }
    }
}
