//! Adds the secret of photowalker's Strava app to the requests that need it,
//! since a program people download cannot keep one.
//!
//! It passes on two grants and a revocation, and nothing else of Strava's API.
//! No code or token is stored or logged, and only Strava is ever sent the
//! secret.

mod strava;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use std::{env, process};
use strava::{Answer, Grant, Strava};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::Semaphore;

/// More than any code or token Strava has issued.
const BODY_BYTES: usize = 4096;

/// Requests waiting on Strava at once, each holding a thread. The rest are
/// turned away rather than queued behind a Strava that has stopped answering.
const WAITING: usize = 32;

struct Service {
    strava: Strava,
    waiting: Arc<Semaphore>,
}

#[derive(Deserialize)]
struct Revocation {
    token: String,
}

fn build_app(strava: Strava) -> Router {
    let service = Arc::new(Service {
        strava,
        waiting: Arc::new(Semaphore::new(WAITING)),
    });
    Router::new()
        .route(
            "/",
            get(|| async {
                "Signs photowalker in to Strava. https://github.com/radiosilence/photowalker\n"
            }),
        )
        .route("/client", get(client))
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .route("/healthz", get(|| async { "ok\n" }))
        .layer(DefaultBodyLimit::max(BODY_BYTES))
        .layer(middleware::from_fn(headers_and_log))
        .with_state(service)
}

async fn client(State(service): State<Arc<Service>>) -> Response {
    Json(serde_json::json!({ "client_id": service.strava.client_id() })).into_response()
}

async fn token(State(service): State<Arc<Service>>, Form(grant): Form<Grant>) -> Response {
    ask(service, move |strava| strava.token(&grant)).await
}

async fn revoke(
    State(service): State<Arc<Service>>,
    Form(revocation): Form<Revocation>,
) -> Response {
    ask(service, move |strava| strava.revoke(&revocation.token)).await
}

/// Asks Strava on a thread of its own. A caller that hangs up does not stop
/// it, since Strava may already have replaced the token.
async fn ask(
    service: Arc<Service>,
    question: impl FnOnce(&Strava) -> Result<Answer, String> + Send + 'static,
) -> Response {
    let Ok(place) = service.waiting.clone().try_acquire_owned() else {
        return fault(StatusCode::SERVICE_UNAVAILABLE, "too busy; try again");
    };
    let asked = tokio::task::spawn_blocking(move || {
        let _place = place;
        question(&service.strava)
    });
    match asked.await {
        Ok(Ok(answer)) => (
            StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY),
            [(header::CONTENT_TYPE, "application/json")],
            answer.body,
        )
            .into_response(),
        Ok(Err(reason)) => {
            println!("{reason}");
            fault(StatusCode::BAD_GATEWAY, "Strava could not be asked")
        }
        Err(_) => fault(StatusCode::INTERNAL_SERVER_ERROR, "failed"),
    }
}

/// In the shape of Strava's own errors.
fn fault(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "message": message }))).into_response()
}

/// Headers every response carries, and one log line each: method, path and
/// status, never the caller or a body. A path no route has could hold
/// anything, so it is not logged. Nor is the probe's, asked every few seconds.
async fn headers_and_log(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let mut response = next.run(request).await;
    let status = response.status();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    match path.as_str() {
        "/healthz" => {}
        "/" | "/client" | "/token" | "/revoke" => {
            println!("{method} {path} {}", status.as_u16());
        }
        _ => println!("{method} {}", status.as_u16()),
    }
    response
}

/// How long the listener stays open after SIGTERM, so Traefik stops routing
/// here before the socket closes: Kubernetes tells both at the same moment.
const DRAIN: Duration = Duration::from_secs(5);

async fn shutdown_signal(mut term: Signal) {
    tokio::select! {
        _ = term.recv() => {
            println!("SIGTERM, draining for {DRAIN:?}");
            tokio::time::sleep(DRAIN).await;
        }
        _ = tokio::signal::ctrl_c() => {}
    }
    println!("shutting down");
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("photowalker-auth: {e}");
        process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let port: u16 = match env::var("PORT") {
        Ok(p) => p.parse().map_err(|_| format!("PORT is not a port: {p}"))?,
        Err(_) => 8080,
    };
    let required = |name: &str| match env::var(name) {
        // A pasted one often brings a newline.
        Ok(value) if !value.trim().is_empty() => Ok(value.trim().to_owned()),
        _ => Err(format!("{name} is not set")),
    };
    let strava = Strava::new(
        env::var("STRAVA_OAUTH").unwrap_or_else(|_| strava::OAUTH.into()),
        required("STRAVA_CLIENT_ID")?,
        required("STRAVA_CLIENT_SECRET")?,
    );

    let term = signal(SignalKind::terminate())
        .map_err(|e| format!("cannot install a SIGTERM handler: {e}"))?;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| format!("cannot bind :{port}: {e}"))?;
    println!("listening on :{port}");

    axum::serve(listener, build_app(strava))
        .with_graceful_shutdown(shutdown_signal(term))
        .await
        .map_err(|e| format!("serve failed: {e}"))
}

#[cfg(test)]
mod tests;
