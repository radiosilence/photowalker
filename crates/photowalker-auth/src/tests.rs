use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;

/// Stands in for Strava: gives every request `status` and `body`, and hands
/// over what it was sent.
fn strava(status: &'static str, body: &'static str) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/oauth", listener.local_addr().expect("address"));
    let (send, sent) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let _ = send.send(read(&mut reader));
            let _ = write!(
                reader.into_inner(),
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, sent)
}

/// A request or an answer, whole.
fn read(reader: &mut impl BufRead) -> String {
    let (mut head, mut length) = (String::new(), 0);
    while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head).expect("line") > 0 {
        let line = head.lines().last().unwrap_or_default().to_lowercase();
        if let Some(value) = line.strip_prefix("content-length:") {
            length = value.trim().parse().expect("length");
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("body");
    head + &String::from_utf8(body).expect("text")
}

async fn start(oauth: String) -> u16 {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let app = build_app(Strava::new(oauth, "12".into(), "hush".into()));
    tokio::spawn(async move { axum::serve(listener, app).await });
    port
}

fn ask(port: u16, line: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    write!(
        stream,
        "{line} HTTP/1.1\r\nHost: x\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("ask");
    read(&mut BufReader::new(stream))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_or_a_refresh_token_goes_to_strava_with_the_secret() {
    let (url, sent) = strava("200 OK", r#"{"access_token":"a"}"#);
    let port = start(url).await;
    for grant in [
        "grant_type=authorization_code&code=a%26client_id%3D9",
        "grant_type=refresh_token&refresh_token=b",
    ] {
        let answer = ask(port, "POST /token", grant);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.ends_with(r#"{"access_token":"a"}"#), "{answer}");
        assert!(answer.contains("cache-control: no-store"), "{answer}");
        let request = sent.recv().expect("asked");
        assert!(request.starts_with("POST /oauth/token "), "{request}");
        let form = format!("client_id=12&client_secret=hush&{grant}");
        assert!(request.ends_with(&form), "{request}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_goes_with_the_secret_as_basic_credentials() {
    let (url, sent) = strava("200 OK", "");
    let port = start(url).await;
    let answer = ask(port, "POST /revoke", "token=b");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let request = sent.recv().expect("asked");
    assert!(request.starts_with("POST /oauth/revoke "), "{request}");
    assert!(request.contains("Basic MTI6aHVzaA=="), "{request}");
    assert!(request.ends_with("\r\n\r\ntoken=b"), "{request}");
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_else_reaches_strava() {
    let (url, sent) = strava("200 OK", "{}");
    let port = start(url).await;
    let long = format!(
        "grant_type=refresh_token&refresh_token={}",
        "b".repeat(5000)
    );
    for (line, body, status) in [
        ("POST /token", "grant_type=client_credentials", "422"),
        ("POST /token", "code=a", "422"),
        ("POST /token", long.as_str(), "413"),
        ("GET /token", "", "405"),
        ("POST /revoke", "", "422"),
        ("GET /activities", "", "404"),
        ("GET /healthz", "", "200"),
    ] {
        let answer = ask(port, line, body);
        assert!(
            answer.starts_with(&format!("HTTP/1.1 {status}")),
            "{line}: {answer}"
        );
    }
    let client = ask(port, "GET /client", "");
    assert!(client.ends_with(r#"{"client_id":"12"}"#), "{client}");
    assert!(sent.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_the_code_is_passed_on_and_one_of_the_app_is_ours() {
    let code = r#"{"message":"Bad Request","errors":[{"resource":"AuthorizationCode","field":"code","code":"invalid"}]}"#;
    let app = r#"{"message":"Bad Request","errors":[{"resource":"Application","field":"client_id","code":"invalid"}]}"#;
    let grant = "grant_type=authorization_code&code=a";
    let port = start(strava("400 Bad Request", code).0).await;
    let answer = ask(port, "POST /token", grant);
    assert!(
        answer.starts_with("HTTP/1.1 400") && answer.ends_with(code),
        "{answer}"
    );
    let port = start(strava("400 Bad Request", app).0).await;
    let answer = ask(port, "POST /token", grant);
    assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
    let port = start(strava("401 Unauthorized", "{}").0).await;
    let answer = ask(port, "POST /revoke", "token=b");
    assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_strava_that_is_down_or_sends_us_elsewhere_is_a_502() {
    let gone = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/oauth", gone.local_addr().expect("address"));
    drop(gone);
    let (elsewhere, sent) = strava("302 Found\r\nLocation: /elsewhere", "");
    for url in [url, elsewhere] {
        let port = start(url).await;
        let answer = ask(port, "POST /revoke", "token=b");
        assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
    }
    assert_eq!(sent.try_iter().count(), 1);
}

/// Read off the wire, where a handshake names its groups in the clear, since
/// ureq does not say what it offers.
#[test]
fn strava_is_offered_a_post_quantum_key_exchange() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("https://{}/oauth", listener.local_addr().expect("address"));
    let client = thread::spawn(|| Strava::new(url, "12".into(), "hush".into()).revoke("b"));
    let (mut stream, _) = listener.accept().expect("accept");
    let mut header = [0; 5];
    stream.read_exact(&mut header).expect("header");
    let mut hello = vec![0; u16::from_be_bytes([header[3], header[4]]).into()];
    stream.read_exact(&mut hello).expect("hello");
    drop((stream, listener));
    assert!(client.join().expect("client").is_err());
    // A key share for X25519MLKEM768, 0x11EC, and its length of 1216.
    let share = [0x11, 0xEC, 0x04, 0xC0];
    assert!(hello.windows(4).any(|bytes| bytes == share), "{hello:x?}");
}
