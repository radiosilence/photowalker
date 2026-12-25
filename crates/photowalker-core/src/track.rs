//! A recorded walk, and where along it a moment falls.
//!
//! Strava records a point every second or so while moving, and none while the
//! watch is paused or has no signal, so a moment can fall in a hole. A short
//! hole, or one whose ends are close together, is filled by a straight line.
//! Across any other the walker could have been anywhere, so a moment in it
//! takes the nearer end if that is recent enough, and otherwise no place.

/// The longest hole a straight line may cross when its ends are far apart.
const HOLE_MS: i64 = 2 * 60 * 1000;

/// How far apart a long hole's ends may be for the walker to count as having
/// stood still: about the length of a pub.
const STILL_METRES: f64 = 60.0;

/// The longest hole to call standing still. A watch paused at the car and
/// started there again hours later may have missed a whole walk.
const STILL_MS: i64 = 60 * 60 * 1000;

const EARTH_METRES: f64 = 6_371_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub latitude: f64,
    pub longitude: f64,
    pub altitude: Option<f64>,
}

impl Place {
    /// None is no place on Earth. An altitude that is not a number is dropped.
    pub fn new(latitude: f64, longitude: f64, altitude: Option<f64>) -> Option<Self> {
        let there = (-90.0..=90.0).contains(&latitude) && (-180.0..=180.0).contains(&longitude);
        there.then(|| Self {
            latitude,
            longitude,
            altitude: altitude.filter(|metres| metres.is_finite()),
        })
    }

    fn metres_to(self, other: Place) -> f64 {
        let (a, b) = (self.latitude.to_radians(), other.latitude.to_radians());
        let half_lat = (b - a) / 2.0;
        let half_lon = (other.longitude - self.longitude).to_radians() / 2.0;
        let h = half_lat.sin().powi(2) + a.cos() * b.cos() * half_lon.sin().powi(2);
        2.0 * EARTH_METRES * h.sqrt().min(1.0).asin()
    }

    fn towards(self, other: Place, fraction: f64) -> Place {
        let mix = |a: f64, b: f64| a + (b - a) * fraction;
        // The short way round, for a walk that crosses the 180th meridian.
        let mut span = other.longitude - self.longitude;
        if span.abs() > 180.0 {
            span -= 360.0 * span.signum();
        }
        let longitude = self.longitude + span * fraction;
        Place {
            latitude: mix(self.latitude, other.latitude),
            longitude: (longitude + 540.0).rem_euclid(360.0) - 180.0,
            altitude: self.altitude.zip(other.altitude).map(|(a, b)| mix(a, b)),
        }
    }
}

/// A walk's points, in time order. Times are Unix milliseconds.
#[derive(Debug)]
pub struct Track(Vec<(i64, Place)>);

impl Track {
    pub fn new(mut points: Vec<(i64, Place)>) -> Self {
        points.retain(|(_, p)| {
            (-90.0..=90.0).contains(&p.latitude) && (-180.0..=180.0).contains(&p.longitude)
        });
        // A file can say NaN, and a photo cannot.
        for (_, place) in &mut points {
            place.altitude = place.altitude.filter(|metres| metres.abs() < 100_000.0);
        }
        points.sort_by_key(|(at, _)| *at);
        Self(points)
    }

    /// The recordings in it, cut at every hole too long to be a pause. Nothing
    /// is lost, since a moment in one has no place either way, and a week in
    /// one file is not mistaken for one long walk.
    pub fn split(self) -> Vec<Self> {
        self.0
            .chunk_by(|(before, _), (after, _)| after - before <= STILL_MS)
            .map(|points| Self(points.to_vec()))
            .collect()
    }

    /// When the first and last points were.
    pub fn span(&self) -> Option<(i64, i64)> {
        Some((self.0.first()?.0, self.0.last()?.0))
    }

    /// Where it began.
    pub fn start(&self) -> Option<Place> {
        self.0.first().map(|(_, place)| *place)
    }

    /// Where the walker was at `at`, and how many milliseconds away the
    /// evidence for it is: 0 on the track itself. None when nothing was
    /// recorded within `slack`.
    pub fn at(&self, at: i64, slack: i64) -> Option<(Place, i64)> {
        let next = self.0.partition_point(|(time, _)| *time < at);
        let before = next.checked_sub(1).map(|i| self.0[i]);
        let after = self.0.get(next).copied();
        if let (Some((t0, a)), Some((t1, b))) = (before, after)
            && (t1 - t0 <= HOLE_MS || (t1 - t0 <= STILL_MS && a.metres_to(b) <= STILL_METRES))
        {
            return Some((a.towards(b, (at - t0) as f64 / (t1 - t0) as f64), 0));
        }
        [before, after]
            .into_iter()
            .flatten()
            .map(|(time, place)| (place, (time - at).abs()))
            .filter(|(_, away)| *away <= slack)
            .min_by_key(|(_, away)| *away)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLACK: i64 = 5 * 60 * 1000;

    fn place(latitude: f64, longitude: f64) -> Place {
        Place {
            latitude,
            longitude,
            altitude: Some(10.0),
        }
    }

    #[test]
    fn a_moment_between_two_points_falls_between_them() {
        let mut end = place(52.0, 1.0);
        end.altitude = Some(20.0);
        let track = Track::new(vec![(0, place(51.0, 0.0)), (10_000, end)]);
        let (at, away) = track.at(2_500, SLACK).expect("on the track");
        assert_eq!(away, 0);
        assert!((at.latitude - 51.25).abs() < 1e-9 && (at.longitude - 0.25).abs() < 1e-9);
        assert_eq!(at.altitude, Some(12.5));
    }

    #[test]
    fn a_moment_just_outside_the_walk_takes_its_end_and_a_later_one_nothing() {
        let track = Track::new(vec![(0, place(51.0, 0.0)), (10_000, place(51.1, 0.0))]);
        assert_eq!(track.at(-SLACK, SLACK), Some((place(51.0, 0.0), SLACK)));
        assert_eq!(track.at(10_000 + SLACK + 1, SLACK), None);
    }

    #[test]
    fn a_watch_paused_for_hours_and_started_again_at_the_car_says_nothing() {
        let hour = 3_600_000;
        let track = Track::new(vec![(0, place(51.0, 0.0)), (3 * hour, place(51.0, 0.0))]);
        assert_eq!(track.at(hour, SLACK), None);
    }

    #[test]
    fn a_moment_in_a_long_hole_is_not_drawn_on_a_straight_line() {
        let hour = 3_600_000;
        let track = Track::new(vec![(0, place(51.0, 0.0)), (hour, place(51.5, 0.0))]);
        assert_eq!(track.at(hour / 2, SLACK), None);
        assert_eq!(track.at(60_000, SLACK), Some((place(51.0, 0.0), 60_000)));
    }

    #[test]
    fn a_pause_that_goes_nowhere_keeps_its_place() {
        let hour = 3_600_000;
        let track = Track::new(vec![(0, place(51.0, 0.0)), (hour, place(51.0001, 0.0))]);
        assert!(track.at(hour / 2, SLACK).is_some());
    }

    #[test]
    fn a_walk_over_the_date_line_does_not_go_round_the_world() {
        let track = Track::new(vec![(0, place(0.0, 179.9)), (1_000, place(0.0, -179.9))]);
        let (at, _) = track.at(750, SLACK).expect("on the track");
        assert!((at.longitude + 179.95).abs() < 1e-6, "{at:?}");
    }
}
