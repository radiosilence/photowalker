//! XMP sidecars: the file beside a raw one in which Lightroom, and most other
//! editors, keep what they know about it. One can hold hours of someone's
//! edits, so the text is changed only where the place goes.

use std::{fmt::Write, ops::Range};

use roxmltree::{Document, Node};

use super::Error;
use crate::track::Place;

const EXIF: &str = "http://ns.adobe.com/exif/1.0/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

const EMPTY: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 </rdf:RDF>
</x:xmpmeta>
"#;

/// Whether some XMP, as bytes, holds a place.
pub fn mentions_place(xmp: &[u8]) -> bool {
    let name = b"GPSLatitude";
    xmp.windows(name.len()).any(|window| window == name)
}

/// The sidecar with the place in it, in place of any it had. `xmp` is None
/// when there is no sidecar yet.
pub fn with_place(xmp: Option<&str>, place: Place) -> Result<String, Error> {
    let xmp = xmp.unwrap_or(EMPTY);
    let document = Document::parse(xmp).map_err(|_| Error::Sidecar)?;
    let rdf = document
        .descendants()
        .find(|node| node.has_tag_name((RDF, "RDF")))
        .ok_or(Error::Sidecar)?;
    let end = xmp[rdf.range()].rfind("</").ok_or(Error::Sidecar)? + rdf.range().start;

    let mut out = xmp.to_owned();
    out.insert_str(end, &description(place));
    // From the end back, so each range still holds; all are before `end`.
    let mut old: Vec<_> = rdf.descendants().flat_map(places).collect();
    old.sort_by_key(|range| range.start);
    for range in old.into_iter().rev() {
        out.replace_range(range, "");
    }
    Ok(out)
}

/// Where a node, or an attribute of it, is part of a place. XMP allows both.
fn places<'a>(node: Node<'a, '_>) -> Vec<Range<usize>> {
    let ours =
        |namespace: Option<&str>, name: &str| namespace == Some(EXIF) && name.starts_with("GPS");
    if ours(node.tag_name().namespace(), node.tag_name().name()) {
        return vec![node.range()];
    }
    node.attributes()
        .filter(|attribute| ours(attribute.namespace(), attribute.name()))
        .map(|attribute| attribute.range())
        .collect()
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

    const PLACE: Place = Place {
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
        let xmp = with_place(None, PLACE).expect("sidecar");
        assert_eq!(values(&xmp, "GPSLatitude"), ["33,30.000000S"]);
        assert_eq!(values(&xmp, "GPSLongitude"), ["151,15.000000E"]);
        assert_eq!(values(&xmp, "GPSAltitude"), ["1250/100"]);
        assert!(mentions_place(xmp.as_bytes()));
    }

    #[test]
    fn a_place_replaces_the_old_one_and_leaves_every_edit() {
        let xmp = with_place(Some(EDITED), PLACE).expect("sidecar");
        assert_eq!(values(&xmp, "GPSLatitude"), ["33,30.000000S"]);
        assert_eq!(values(&xmp, "GPSAltitude"), ["1250/100"]);
        assert_eq!(values(&xmp, "ExposureTime"), ["1/250"]);
        assert!(xmp.contains(r#"crs:Exposure2012="+0.35""#));
        assert!(xmp.starts_with("<?xpacket begin") && xmp.ends_with(r#"<?xpacket end="w"?>"#));
    }

    #[test]
    fn what_is_not_xmp_is_refused() {
        for text in [
            "",
            "<a/>",
            "not xml",
            "<a",
            r#"<r:RDF xmlns:r="http://www.w3.org/1999/02/22-rdf-syntax-ns#"/>"#,
        ] {
            assert!(
                matches!(with_place(Some(text), PLACE), Err(Error::Sidecar)),
                "{text}"
            );
        }
    }
}
