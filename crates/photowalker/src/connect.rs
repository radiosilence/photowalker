//! Signing in: Strava's page opens in the browser and sends it back to a
//! server that lives for as long as the sign-in does, on this computer's
//! loopback address, which Strava accepts for every app.

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use url::Url;

use crate::{
    credentials::{App, Credentials},
    strava::Strava,
};

/// Long enough to find a password; short enough that Lightroom is not left
/// waiting on a tab somebody closed.
const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// More than any browser's request line and headers.
const REQUEST_BYTES: usize = 32 * 1024;

pub fn connect(strava: &Strava, app: Option<App>, browse: bool) -> Result<Credentials> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let redirect = format!("http://127.0.0.1:{}/", listener.local_addr()?.port());
    let state = random()?;
    let page = strava.sign_in_page(app.as_ref(), &redirect, &state)?;
    eprintln!("Sign in to Strava at {page}");
    if browse {
        open::that_detached(page.as_str()).context("opening the browser")?;
    }

    let (mut browser, answer) = wait(listener, state)?;
    let result = match answer {
        Ok(code) => strava.exchange(app, &code).and_then(|credentials| {
            credentials.save()?;
            Ok(credentials)
        }),
        Err(refusal) => Err(anyhow::anyhow!("Strava did not allow it: {refusal}")),
    };
    // Said only now, so the page never claims a connection that then failed.
    // The browser may be gone, which changes nothing.
    let _ = match &result {
        Ok(_) => reply(
            &mut browser,
            "200 OK",
            "Connected. You can close this page.",
        ),
        Err(_) => reply(
            &mut browser,
            "400 Bad Request",
            "That did not work. photowalker says why, where you started it.",
        ),
    };
    result
}

type Answer = (TcpStream, Result<String, String>);

/// The first request that carries this sign-in's `state`. Each connection has
/// a thread, because browsers open spare ones and send nothing on them.
fn wait(listener: TcpListener, state: String) -> Result<Answer> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (send, state) = (send.clone(), state.clone());
            thread::spawn(move || {
                if let Some(answer) = hear(stream, &state) {
                    let _ = send.send(answer);
                }
            });
        }
    });
    match receive.recv_timeout(PATIENCE) {
        Ok(answer) => Ok(answer),
        Err(_) => bail!("nobody signed in to Strava within five minutes"),
    }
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
    use super::answer;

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
