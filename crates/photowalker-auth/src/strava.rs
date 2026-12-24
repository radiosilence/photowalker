//! Strava's two OAuth endpoints that want the app's secret.
//! <https://developers.strava.com/docs/authentication/>

use base64::{Engine, prelude::BASE64_STANDARD};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use ureq::http::header::AUTHORIZATION;

pub const OAUTH: &str = "https://www.strava.com/oauth";

/// Shorter than photowalker waits, so it hears what went wrong.
const PATIENCE: Duration = Duration::from_secs(20);

/// Far more than Strava's answer, which holds the tokens and a short profile.
const ANSWER_BYTES: u64 = 64 * 1024;

/// The only grants passed on. No `Debug`, so neither can reach a log.
#[derive(Deserialize)]
#[serde(tag = "grant_type", rename_all = "snake_case")]
pub enum Grant {
    AuthorizationCode { code: String },
    RefreshToken { refresh_token: String },
}

/// Strava's answer, as it came.
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Deserialize)]
struct Refusal {
    #[serde(default)]
    errors: Vec<Reason>,
}

#[derive(Deserialize)]
struct Reason {
    resource: Option<String>,
}

pub struct Strava {
    http: ureq::Agent,
    oauth: String,
    client_id: String,
    client_secret: String,
}

impl Strava {
    pub fn new(oauth: String, client_id: String, client_secret: String) -> Self {
        Self {
            http: agent(),
            oauth,
            client_id,
            client_secret,
        }
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn token(&self, grant: &Grant) -> Result<Answer, String> {
        let (kind, name, value) = match grant {
            Grant::AuthorizationCode { code } => ("authorization_code", "code", code),
            Grant::RefreshToken { refresh_token } => {
                ("refresh_token", "refresh_token", refresh_token)
            }
        };
        let answer = self.post(
            "token",
            None,
            &[
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
                ("grant_type", kind),
                (name, value),
            ],
        )?;
        // Told apart from a bad code or token, which signing in again mends:
        // only a new secret mends this.
        let blames_app = serde_json::from_slice::<Refusal>(&answer.body).is_ok_and(|refusal| {
            refusal
                .errors
                .iter()
                .any(|reason| reason.resource.as_deref() == Some("Application"))
        });
        if (400..500).contains(&answer.status) && blames_app {
            return Err(app_refused("token"));
        }
        Ok(answer)
    }

    pub fn revoke(&self, token: &str) -> Result<Answer, String> {
        let app = BASE64_STANDARD.encode(format!("{}:{}", self.client_id, self.client_secret));
        let answer = self.post("revoke", Some(&format!("Basic {app}")), &[("token", token)])?;
        // Strava answers 200 for a token it does not know.
        if answer.status == 401 {
            return Err(app_refused("revoke"));
        }
        Ok(answer)
    }

    fn post(
        &self,
        endpoint: &str,
        authorization: Option<&str>,
        form: &[(&str, &str)],
    ) -> Result<Answer, String> {
        let mut request = self.http.post(format!("{}/{endpoint}", self.oauth));
        if let Some(authorization) = authorization {
            request = request.header(AUTHORIZATION, authorization);
        }
        let failed = |e: ureq::Error| format!("Strava's {endpoint} endpoint: {e}");
        let mut response = request.send_form(form.iter().copied()).map_err(failed)?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            return Err(format!("Strava's {endpoint} endpoint has moved ({status})"));
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(ANSWER_BYTES)
            .read_to_vec()
            .map_err(failed)?;
        Ok(Answer { status, body })
    }
}

fn app_refused(endpoint: &str) -> String {
    format!("Strava's {endpoint} endpoint refused the app's own ID or secret")
}

/// rustls with webpki's roots compiled in, since a scratch image has no
/// certificate store, and on ring, which builds for musl without CMake. rustls
/// deprecates ring's provider for lacking post-quantum key exchange.
#[allow(deprecated)]
fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(PATIENCE))
        // The secret goes to the address above and nowhere it points to.
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
}
