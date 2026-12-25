//! Strava's API, as far as this needs it: signing in, listing activities and
//! reading where one went. <https://developers.strava.com/docs/reference/>

use std::time::Duration;

use anyhow::{Context, Result, bail};
use jiff::{
    Timestamp,
    tz::{Offset, TimeZone},
};
use photowalker_core::{
    matching::Walk,
    track::{Place, Track},
};
use reqwest::{
    StatusCode,
    blocking::{Client, RequestBuilder, Response},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use url::Url;

use crate::credentials::{App, Credentials, Tokens};

/// Moves to `https://api-v3.strava.com`, which opens on 4 January 2027. Strava
/// has not said when this one closes.
const API: &str = "https://www.strava.com/api/v3";
const OAUTH: &str = "https://www.strava.com/oauth";

/// Where a person looks at an activity: its id follows.
pub const ACTIVITY: &str = "https://www.strava.com/activities/";

/// Adds the secret of photowalker's own Strava app to a sign-in, a renewal or
/// a revocation: `crates/photowalker-auth`.
const SERVICE: &str = "https://photowalker.blit.cc";

/// Includes walks only their owner can see, and the parts of any walk that a
/// privacy zone hides, such as the first streets from home.
pub const SCOPE: &str = "activity:read_all";

/// The most Strava returns at once.
const PAGE: usize = 200;

/// Refreshed when it has less than this left, so it outlives a run.
const FRESH_SECONDS: i64 = 300;

pub struct Strava {
    http: Client,
    api: String,
    oauth: String,
    service: String,
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    refresh_token: String,
    expires_at: i64,
    scope: Option<String>,
    athlete: Option<Athlete>,
}

#[derive(Deserialize)]
struct SharedApp {
    client_id: String,
}

#[derive(Deserialize)]
struct Athlete {
    firstname: Option<String>,
}

/// What Strava says of a walk besides when it was.
#[derive(Clone, Debug)]
pub struct Activity {
    pub id: u64,
    pub metres: Option<f64>,
    /// In Strava's words, such as `Hike` or `TrailRun`.
    pub sport: Option<String>,
}

#[derive(Deserialize)]
struct Summary {
    id: u64,
    name: String,
    distance: Option<f64>,
    sport_type: Option<String>,
    start_date: Timestamp,
    /// Local time written as though it were UTC.
    start_date_local: Timestamp,
    elapsed_time: i64,
    #[serde(default)]
    start_latlng: Option<Vec<f64>>,
}

#[derive(Deserialize, Serialize)]
struct Stream<T> {
    data: Vec<T>,
}

/// Where a walk went, as Strava tells it: a list of each kind of number.
#[derive(Deserialize, Serialize)]
pub struct Streams {
    time: Option<Stream<i64>>,
    latlng: Option<Stream<[f64; 2]>>,
    altitude: Option<Stream<f64>>,
}

impl Strava {
    pub fn new() -> Result<Self> {
        Self::at(std::env::var("PHOTOWALKER_STRAVA").ok().as_deref())
    }

    /// Tests point this at a server of their own; None is Strava's.
    pub(crate) fn at(test: Option<&str>) -> Result<Self> {
        let base = |real: &str, path: &str| match test {
            Some(url) => format!("{url}{path}"),
            None => real.to_owned(),
        };
        Ok(Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .user_agent("photowalker")
                .build()?,
            api: base(API, "/api"),
            oauth: base(OAUTH, "/oauth"),
            service: base(SERVICE, "/service"),
        })
    }

    /// The page on which the user lets the app read their walks.
    pub fn sign_in_page(&self, app: Option<&App>, redirect: &str, state: &str) -> Result<Url> {
        let client_id = match app {
            Some(app) => app.client_id.clone(),
            None => {
                let request = self.http.get(format!("{}/client", self.service));
                parse::<SharedApp>(self.served(request)?)?.client_id
            }
        };
        Ok(Url::parse_with_params(
            &format!("{}/authorize", self.oauth),
            [
                ("client_id", client_id.as_str()),
                ("redirect_uri", redirect),
                ("response_type", "code"),
                ("approval_prompt", "auto"),
                ("scope", SCOPE),
                ("state", state),
            ],
        )?)
    }

    pub fn exchange(&self, app: Option<App>, code: &str) -> Result<Credentials> {
        let answer = self.token(
            app.as_ref(),
            &[("grant_type", "authorization_code"), ("code", code)],
        )?;
        // The user can untick a scope and still press Authorize.
        let granted = answer.scope.as_deref().unwrap_or(SCOPE);
        if !granted.split([' ', ',']).any(|scope| scope == SCOPE) {
            bail!(
                "Strava was not allowed to share private activities; connect again and leave that box ticked"
            );
        }
        Ok(Credentials {
            name: answer.athlete.and_then(|athlete| athlete.firstname),
            home: TimeZone::system().iana_name().map(str::to_owned),
            app,
            tokens: Tokens {
                access: answer.access_token,
                refresh: answer.refresh_token,
                expires_at: answer.expires_at,
            },
        })
    }

    /// Renews the access token when it is running out. Strava forgets the old
    /// refresh token at once, so the new one is saved before anything else.
    pub fn renew(&self, credentials: &mut Credentials) -> Result<()> {
        if credentials.tokens.expires_at - Timestamp::now().as_second() > FRESH_SECONDS {
            return Ok(());
        }
        let refresh = credentials.tokens.refresh.clone();
        let answer = self.token(
            credentials.app.as_ref(),
            &[("grant_type", "refresh_token"), ("refresh_token", &refresh)],
        )?;
        credentials.tokens = Tokens {
            access: answer.access_token,
            refresh: answer.refresh_token,
            expires_at: answer.expires_at,
        };
        credentials.save()
    }

    pub fn revoke(&self, credentials: &Credentials) -> Result<()> {
        let form = [("token", &credentials.tokens.refresh)];
        match &credentials.app {
            Some(app) => send(
                self.http
                    .post(format!("{}/revoke", self.oauth))
                    .basic_auth(&app.client_id, Some(&app.client_secret))
                    .form(&form),
            )?,
            None => self.served(
                self.http
                    .post(format!("{}/revoke", self.service))
                    .form(&form),
            )?,
        };
        Ok(())
    }

    /// Every activity with a route that started between two instants, oldest
    /// first. A ride is as good as a walk.
    pub fn walks(
        &self,
        credentials: &Credentials,
        after: i64,
        before: i64,
    ) -> Result<Vec<(Activity, Walk)>> {
        let mut walks = Vec::new();
        for page in 1.. {
            let request = self
                .http
                .get(format!("{}/athlete/activities", self.api))
                .bearer_auth(&credentials.tokens.access)
                .query(&[("after", after / 1000), ("before", before / 1000)])
                .query(&[("page", page), ("per_page", PAGE)]);
            let found: Vec<Summary> = read(request)?;
            let last = found.is_empty();
            for activity in found {
                if activity.start_latlng.is_none_or(|at| at.is_empty()) {
                    continue;
                }
                let start = activity.start_date.as_millisecond();
                let ahead = activity.start_date_local.as_second() - activity.start_date.as_second();
                let walk = Walk {
                    name: activity.name,
                    start,
                    end: start + activity.elapsed_time * 1000,
                    offset: Offset::from_seconds(ahead.try_into()?)?,
                };
                let activity = Activity {
                    id: activity.id,
                    metres: activity.distance,
                    sport: activity.sport_type,
                };
                walks.push((activity, walk));
            }
            // A page can come back short without being the last.
            if last {
                break;
            }
        }
        walks.sort_by_key(|(_, walk)| walk.start);
        Ok(walks)
    }

    pub fn streams(&self, credentials: &Credentials, id: u64) -> Result<Streams> {
        let request = self
            .http
            .get(format!("{}/activities/{}/streams", self.api, id))
            .bearer_auth(&credentials.tokens.access)
            .query(&[("keys", "time,latlng,altitude"), ("key_by_type", "true")]);
        read(request)
    }

    fn token(&self, app: Option<&App>, grant: &[(&str, &str)]) -> Result<TokenAnswer> {
        let answer = match app {
            Some(app) => {
                let secret = [
                    ("client_id", app.client_id.as_str()),
                    ("client_secret", app.client_secret.as_str()),
                ];
                self.http
                    .post(format!("{}/token", self.oauth))
                    .form(&[&secret, grant].concat())
                    .send()
                    .context("cannot reach Strava")?
            }
            None => self.served(
                self.http
                    .post(format!("{}/token", self.service))
                    .form(grant),
            )?,
        };
        if matches!(
            answer.status(),
            StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED
        ) {
            match app {
                Some(_) => bail!(
                    "Strava refused the sign-in; check the client ID and secret, and connect again"
                ),
                None => bail!("Strava refused the sign-in; connect again"),
            }
        }
        parse(checked(answer)?)
    }

    /// Asks the service. It passes Strava's answers on as they came, so a
    /// limit or a failure can be either's.
    fn served(&self, request: RequestBuilder) -> Result<Response> {
        let answer = request
            .send()
            .context("cannot reach photowalker's sign-in service")?;
        match answer.status() {
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                bail!(
                    "Strava, or photowalker's sign-in service, is taking no more requests for now; try again in a quarter of an hour"
                )
            }
            status if status.is_server_error() || status == StatusCode::NOT_FOUND => {
                bail!(
                    "Strava, or photowalker's sign-in service, is not working ({status}); try again later"
                )
            }
            _ => Ok(answer),
        }
    }
}

impl Streams {
    /// Whether it says where the walk went. Strava can answer before it has
    /// finished with an activity, and the next answer may be better.
    pub fn is_whole(&self) -> bool {
        self.time.as_ref().is_some_and(|time| !time.data.is_empty())
            && self.latlng.as_ref().is_some_and(|at| !at.data.is_empty())
    }

    /// Its points, for a walk that started at `start`.
    pub fn track(self, start: i64) -> Track {
        let (Some(time), Some(latlng)) = (self.time, self.latlng) else {
            return Track::new(Vec::new());
        };
        let altitude = self.altitude.map(|stream| stream.data).unwrap_or_default();
        let points = time.data.into_iter().zip(latlng.data).enumerate();
        Track::new(
            points
                .map(|(i, (seconds, [latitude, longitude]))| {
                    let place = Place {
                        latitude,
                        longitude,
                        altitude: altitude.get(i).copied(),
                    };
                    (start + seconds * 1000, place)
                })
                .collect(),
        )
    }
}

fn read<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
    parse(send(request)?)
}

fn parse<T: DeserializeOwned>(answer: Response) -> Result<T> {
    answer.json().context("Strava's answer was not understood")
}

fn send(request: RequestBuilder) -> Result<Response> {
    checked(request.send().context("cannot reach Strava")?)
}

fn checked(answer: Response) -> Result<Response> {
    #[derive(Deserialize)]
    struct Fault {
        message: String,
    }
    let status = answer.status();
    if status.is_success() {
        return Ok(answer);
    }
    match status {
        StatusCode::UNAUTHORIZED => {
            bail!("Strava no longer accepts this connection; connect again")
        }
        StatusCode::TOO_MANY_REQUESTS => {
            bail!(
                "Strava's request limit is used up; it resets every quarter of an hour, and the day's at midnight UTC"
            )
        }
        _ => {}
    }
    match answer.json::<Fault>() {
        Ok(fault) => bail!("Strava answered {status}: {}", fault.message),
        Err(_) => bail!("Strava answered {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_with_no_route_in_it_is_not_worth_keeping() {
        let whole = |text| {
            serde_json::from_str::<Streams>(text)
                .expect("streams")
                .is_whole()
        };
        assert!(whole(
            r#"{"time": {"data": [0]}, "latlng": {"data": [[30.0, 31.0]]}}"#
        ));
        for answer in [
            "{}",
            r#"{"time": {"data": [0]}}"#,
            r#"{"time": {"data": []}, "latlng": {"data": []}}"#,
        ] {
            assert!(!whole(answer), "{answer}");
        }
    }
}
