//! Signing in: Strava's page opens in the browser and sends it back to a
//! server that lives for as long as the sign-in does, on this computer's
//! loopback address, which Strava accepts for every app.

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use url::Url;

use crate::{
    cache::Cache,
    credentials::{App, Credentials},
    strava::Strava,
};

/// Long enough to find a password; short enough that Lightroom is not left
/// waiting on a tab somebody closed.
const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// More than any browser's request line and headers.
const REQUEST_BYTES: usize = 32 * 1024;

type Answer = (TcpStream, Result<String, String>);

/// A sign-in under way. The server stops with it.
pub struct SignIn {
    app: Option<App>,
    page: Url,
    address: SocketAddr,
    done: Arc<AtomicBool>,
    answers: Receiver<Option<Answer>>,
    stop: Stop,
}

/// Ends a sign-in nobody is waiting for any more, from another thread.
#[derive(Clone)]
pub struct Stop(Sender<Option<Answer>>);

impl Stop {
    pub fn stop(&self) {
        // One that is over already has nobody to hear it.
        let _ = self.0.send(None);
    }
}

impl SignIn {
    pub fn start(strava: &Strava, app: Option<App>) -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = listener.local_addr()?;
        let redirect = format!("http://127.0.0.1:{}/", address.port());
        let state = random()?;
        let page = strava.sign_in_page(app.as_ref(), &redirect, &state)?;
        let done = Arc::new(AtomicBool::new(false));
        let (send, answers) = mpsc::channel();
        listen(listener, state, send.clone(), done.clone());
        Ok(Self {
            app,
            page,
            address,
            done,
            answers,
            stop: Stop(send),
        })
    }

    /// Where the user lets photowalker in.
    pub fn page(&self) -> &Url {
        &self.page
    }

    pub fn stopper(&self) -> Stop {
        self.stop.clone()
    }

    /// Waits for the user, and saves the sign-in. None when it was stopped, and
    /// then nothing is saved, even if Strava had allowed it already.
    pub fn finish(self, strava: &Strava) -> Result<Option<Credentials>> {
        self.finish_with(strava, Credentials::save)
    }

    fn finish_with(
        mut self,
        strava: &Strava,
        save: impl FnOnce(&Credentials) -> Result<()>,
    ) -> Result<Option<Credentials>> {
        let (mut browser, answer) = match self.answers.recv_timeout(PATIENCE) {
            Ok(Some(answer)) => answer,
            Ok(None) => return Ok(None),
            Err(_) => bail!("nobody signed in to Strava within five minutes"),
        };
        let app = self.app.take();
        let result = match answer {
            Ok(code) => strava.exchange(app, &code).and_then(|credentials| {
                let mut since = std::iter::from_fn(|| self.answers.try_recv().ok());
                if since.any(|said| said.is_none()) {
                    // Dropped and not revoked, which could end the same
                    // person's sign-in on another computer.
                    return Ok(None);
                }
                save(&credentials)?;
                Ok(Some(credentials))
            }),
            Err(refusal) => Err(anyhow::anyhow!("Strava did not allow it: {refusal}")),
        };
        // Said only now, so the page never claims a connection that then
        // failed. The browser may be gone, which changes nothing.
        let _ = match &result {
            Ok(Some(_)) => reply(
                &mut browser,
                "200 OK",
                "Connected. You can close this page.",
            ),
            Ok(None) => reply(
                &mut browser,
                "200 OK",
                "Cancelled in photowalker, so it is not connected. You can close this page.",
            ),
            Err(_) => reply(
                &mut browser,
                "400 Bad Request",
                "That did not work. photowalker says why, where you started it.",
            ),
        };
        result
    }
}

impl Drop for SignIn {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        // It looks only when somebody calls.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(1));
    }
}

/// Gives up access to Strava and forgets the sign-in, and the walks kept.
/// Forgotten here whatever Strava says, since that was the point.
pub fn disconnect() -> Result<()> {
    const ELSEWHERE: &str = "forgotten here, but remove it at strava.com/settings/apps too";
    // Whether or not they could be deleted, the sign-in goes too.
    let walks = Cache::forget().context("deleting the walks kept from Strava");
    let mut credentials = match Credentials::load() {
        Ok(Some(credentials)) => credentials,
        Ok(None) => return walks,
        // Damaged, it can still hold the app's secret.
        Err(error) => {
            Credentials::forget()?;
            return Err(error).context(ELSEWHERE);
        }
    };
    let strava = Strava::new()?;
    let revoked = strava
        .renew(&mut credentials)
        .and_then(|()| strava.revoke(&credentials));
    Credentials::forget()?;
    revoked.context(ELSEWHERE)?;
    walks
}

/// Passes on the first request that carries this sign-in's `state`. Each
/// connection has a thread, because browsers open spare ones and send nothing
/// on them.
fn listen(
    listener: TcpListener,
    state: String,
    send: Sender<Option<Answer>>,
    done: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if done.load(Ordering::Relaxed) {
                break;
            }
            let (send, state) = (send.clone(), state.clone());
            thread::spawn(move || {
                if let Some(answer) = hear(stream, &state) {
                    let _ = send.send(Some(answer));
                }
            });
        }
    });
}

fn hear(mut stream: TcpStream, state: &str) -> Option<Answer> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let mut request = Vec::new();
    let mut chunk = [0; 4096];
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 || request.len() + read > REQUEST_BYTES {
            return None;
        }
        request.extend_from_slice(&chunk[..read]);
    }
    match answer(&String::from_utf8_lossy(&request), state) {
        Some(answer) => Some((stream, answer)),
        None => {
            // The favicon, or another page trying its luck. The sign-in goes on.
            let _ = reply(&mut stream, "404 Not Found", "Nothing here.");
            None
        }
    }
}

fn answer(request: &str, state: &str) -> Option<Result<String, String>> {
    let target = request.strip_prefix("GET ")?.split(' ').next()?;
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let field = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if field("state")? != state {
        return None;
    }
    match field("error") {
        Some(error) => Some(Err(error)),
        None => field("code").map(Ok),
    }
}

fn reply(stream: &mut TcpStream, status: &str, text: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )
}

fn random() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sign-in whose browser has come back with a code, and a Strava that
    /// takes it.
    fn answered() -> (SignIn, Strava, TcpStream) {
        let tokens = r#"{"access_token":"a","refresh_token":"r","expires_at":9999999999}"#;
        let strava = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
        let url = format!("http://{}", strava.local_addr().expect("an address"));
        thread::spawn(move || {
            for mut stream in strava.incoming().flatten() {
                let _ = stream.read(&mut [0; 4096]);
                let _ = reply(&mut stream, "200 OK", tokens);
            }
        });
        let own = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
        let address = own.local_addr().expect("an address");
        let browser = TcpStream::connect(address).expect("a browser");
        let (stream, _) = own.accept().expect("a connection");
        let (send, answers) = mpsc::channel();
        send.send(Some((stream, Ok("code".into())))).expect("sent");
        let sign_in = SignIn {
            app: None,
            page: Url::parse(&url).expect("a page"),
            address,
            done: Arc::default(),
            answers,
            stop: Stop(send),
        };
        (sign_in, Strava::at(Some(&url)).expect("strava"), browser)
    }

    #[test]
    fn a_sign_in_stopped_after_strava_allowed_it_is_not_saved() {
        let (sign_in, strava, mut browser) = answered();
        sign_in.stopper().stop();
        let saved = sign_in.finish_with(&strava, |_| panic!("it was saved"));
        assert!(saved.expect("stopped").is_none());
        let mut page = String::new();
        browser.read_to_string(&mut page).expect("a page");
        assert!(page.contains("not connected"), "{page}");

        let (sign_in, strava, _browser) = answered();
        let mut saves = 0;
        let kept = sign_in.finish_with(&strava, |_| {
            saves += 1;
            Ok(())
        });
        assert_eq!(kept.expect("kept").expect("tokens").tokens.refresh, "r");
        assert_eq!(saves, 1);
    }

    #[test]
    fn only_a_request_with_this_sign_ins_state_is_an_answer() {
        let ask = |target: &str| answer(&format!("GET {target} HTTP/1.1\r\n\r\n"), "ours");
        assert_eq!(
            ask("/?state=ours&code=a%2Fb&scope=x"),
            Some(Ok("a/b".into()))
        );
        assert_eq!(
            ask("/?state=ours&error=access_denied"),
            Some(Err("access_denied".into()))
        );
        assert_eq!(ask("/?state=theirs&code=ab"), None);
        assert_eq!(ask("/?code=ab"), None);
        assert_eq!(ask("/favicon.ico"), None);
    }
}
