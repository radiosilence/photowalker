//! The built program, and the plug-in's own Lua running it, against a stand-in
//! for Strava on a real socket. Lightroom itself is the one part not here:
//! `lightroom.lua` stands in for its SDK.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
};

use mlua::{Lua, Table};
use serde_json::{Value, json};
use tempfile::TempDir;

const BINARY: &str = env!("CARGO_BIN_EXE_photowalker");

/// Answers as Strava's documentation shows, and keeps the requests.
struct Strava {
    url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Strava {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = requests.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let kept = kept.clone();
                thread::spawn(move || serve(stream, &kept));
            }
        });
        Self { url, requests }
    }

    fn asked(&self, what: &str) -> usize {
        let requests = self.requests.lock().expect("lock");
        requests.iter().filter(|r| r.contains(what)).count()
    }
}

fn serve(stream: TcpStream, kept: &Mutex<Vec<String>>) {
    let mut reader = BufReader::new(stream);
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().expect("length");
        }
        head.push_str(&line);
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("body");
    let request = head + &String::from_utf8(body).expect("text");
    let (status, answer) = respond(&request);
    kept.lock().expect("lock").push(request);
    let answer = answer.to_string();
    let _ = write!(
        reader.into_inner(),
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
        answer.len()
    );
}

fn respond(request: &str) -> (&'static str, Value) {
    let refused = (
        "401 Unauthorized",
        json!({"message": "Authorization Error", "errors": []}),
    );
    let tokens = json!({
        "token_type": "Bearer", "access_token": "access-2", "refresh_token": "refresh-2",
        "expires_at": 4_000_000_000_i64, "expires_in": 21600,
    });
    // photowalker-auth, which passes Strava's answers on.
    let service = request.contains(" /service/");
    if service {
        assert!(!request.contains("secret") && !request.contains("authorization:"));
    }
    if request.starts_with("GET /service/client") {
        return ("200 OK", json!({"client_id": "34"}));
    }
    if request.contains("code=busy") {
        return (
            "429 Too Many Requests",
            json!({"message": "Rate Limit Exceeded"}),
        );
    }
    if request.contains("code=down") {
        return (
            "502 Bad Gateway",
            json!({"message": "Strava could not be asked"}),
        );
    }
    if request.starts_with("POST /oauth/token") || request.starts_with("POST /service/token") {
        if request.contains("code=good") {
            let mut answer = tokens;
            answer["scope"] = json!("read activity:read_all");
            answer["athlete"] = json!({"id": 1, "firstname": "Bubbles"});
            return ("200 OK", answer);
        }
        if request.contains("code=unticked") {
            let mut answer = tokens;
            answer["scope"] = json!("read");
            return ("200 OK", answer);
        }
        if request.contains("refresh_token=refresh-1") {
            return ("200 OK", tokens);
        }
        return (
            "400 Bad Request",
            json!({"message": "Bad Request", "errors": []}),
        );
    }
    if request.starts_with("POST /oauth/revoke") || request.starts_with("POST /service/revoke") {
        return ("200 OK", Value::Null);
    }
    if !request
        .to_lowercase()
        .contains("authorization: bearer access-2")
    {
        return refused;
    }
    if request.starts_with("GET /api/activities/7/streams?") {
        let minutes: Vec<i64> = (0..=74).collect();
        let stream = |data: Vec<Value>| json!({"data": data, "series_type": "distance", "original_size": 75, "resolution": "high"});
        return (
            "200 OK",
            json!({
                "time": stream(minutes.iter().map(|m| json!(m * 60)).collect()),
                "latlng": stream(minutes.iter().map(|m| json!([30.0 + *m as f64 / 1000.0, 31.0])).collect()),
                "altitude": stream(minutes.iter().map(|m| json!(20.0 + *m as f64)).collect()),
            }),
        );
    }
    if request.starts_with("GET /api/athlete/activities?") {
        if !request.contains("page=1&") {
            return ("200 OK", json!([]));
        }
        let walk = |id: u64, name: &str, latlng: Value| {
            json!({
                "id": id, "name": name, "sport_type": "Walk", "elapsed_time": 74 * 60,
                "start_date": "2026-12-15T07:42:00Z", "start_date_local": "2026-12-15T09:42:00Z",
                "timezone": "(GMT+02:00) Africa/Cairo", "utc_offset": 7200.0, "start_latlng": latlng,
            })
        };
        return (
            "200 OK",
            json!([
                walk(7, "Morning\tWalk", json!([30.0, 31.0])),
                walk(8, "Yoga", json!([]))
            ]),
        );
    }
    (
        "404 Not Found",
        json!({"message": "Record Not Found", "errors": []}),
    )
}

/// A home directory of its own, so no test sees a real sign-in.
struct Home(TempDir);

impl Home {
    fn new() -> Self {
        Self(TempDir::new().expect("temp"))
    }

    fn credentials(&self) -> PathBuf {
        self.0.path().join("photowalker/credentials.json")
    }

    /// Signed in, with an access token that ran out.
    fn signed_in() -> Self {
        Self::signed_in_by(Value::Null)
    }

    fn signed_in_by(app: Value) -> Self {
        let home = Self::new();
        fs::create_dir(home.0.path().join("photowalker")).expect("directory");
        let credentials = json!({
            "app": app,
            "tokens": {"access": "access-1", "refresh": "refresh-1", "expires_at": 0},
            "name": "Bubbles",
        });
        fs::write(home.credentials(), credentials.to_string()).expect("write");
        home
    }

    fn settle(&self, command: &mut Command, strava: &Strava) {
        command
            .env("PHOTOWALKER_DIR", self.0.path().join("photowalker"))
            .env("PHOTOWALKER_STRAVA", &strava.url)
            .env("NO_PROXY", "127.0.0.1")
            .env("TZ", "Europe/London");
    }

    fn start(&self, strava: &Strava, arguments: &[&str], input: &str) -> Child {
        let mut command = Command::new(BINARY);
        self.settle(&mut command, strava);
        let mut child = command
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input.as_bytes()).expect("input");
        child
    }

    /// Its output, or its error.
    fn run(&self, strava: &Strava, arguments: &[&str], input: &str) -> Result<String, String> {
        finish(self.start(strava, arguments, input))
    }
}

fn finish(child: Child) -> Result<String, String> {
    let output = child.wait_with_output().expect("finish");
    let text = |bytes| String::from_utf8(bytes).expect("text");
    if output.status.success() {
        Ok(text(output.stdout))
    } else {
        Err(text(output.stderr))
    }
}

fn own_app() -> Value {
    json!({"client_id": "12", "client_secret": "hush"})
}

/// Signs in as a browser would, coming back with `query`: through an app of
/// the user's own, or photowalker's.
fn sign_in(
    home: &Home,
    strava: &Strava,
    own: bool,
    query: &str,
) -> (Result<String, String>, String) {
    let mut child = if own {
        let arguments = ["connect", "--no-browser", "--own-app"];
        home.start(strava, &arguments, "12\nhush\n")
    } else {
        home.start(strava, &["connect", "--no-browser"], "")
    };
    let mut line = String::new();
    let mut errors = BufReader::new(child.stderr.take().expect("stderr"));
    errors.read_line(&mut line).expect("address");
    let page = url::Url::parse(line.trim().rsplit(' ').next().expect("address")).expect("url");
    let field = |name: &str| {
        let (_, value) = page.query_pairs().find(|(key, _)| key == name).expect(name);
        value.into_owned()
    };
    assert_eq!(field("scope"), "activity:read_all");
    assert_eq!(field("client_id"), if own { "12" } else { "34" });
    let back = url::Url::parse(&field("redirect_uri")).expect("redirect");
    let visit = |target: String| {
        let port = back.port().expect("port");
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").expect("ask");
        let mut answer = String::new();
        stream.read_to_string(&mut answer).expect("answer");
        answer
    };
    let _idle = TcpStream::connect(("127.0.0.1", back.port().expect("port"))).expect("connect");
    assert!(visit("/?state=guess&code=good".into()).contains("404"));
    let answer = visit(format!("/?state={}&{query}", field("state")));
    let mut rest = String::new();
    errors.read_to_string(&mut rest).expect("errors");
    (finish(child).map_err(|_| rest), answer)
}

#[test]
fn signing_in_keeps_the_tokens_where_only_their_owner_can_read_them() {
    for own in [false, true] {
        let (home, strava) = (Home::new(), Strava::start());
        let query = "code=good&scope=read,activity:read_all";
        let (result, page) = sign_in(&home, &strava, own, query);
        assert_eq!(result.expect("connected"), "Connected as Bubbles\n");
        assert!(page.contains("200 OK"), "{page}");
        let mode = fs::metadata(home.credentials())
            .expect("saved")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(
            home.run(&strava, &["status"], "").expect("status"),
            "Connected as Bubbles\n"
        );
        assert_eq!(strava.asked(" /service/") == 0, own);
    }
}

#[test]
fn a_sign_in_refused_or_without_private_walks_is_not_kept() {
    let (home, strava) = (Home::new(), Strava::start());
    for (own, query, reason) in [
        (false, "error=access_denied", "access_denied"),
        (false, "code=unticked", "leave that box ticked"),
        (false, "code=bad", "refused the sign-in; connect again"),
        (false, "code=busy", "try again in a quarter of an hour"),
        (false, "code=down", "is not working (502"),
        (true, "code=bad", "check the client ID and secret"),
    ] {
        let (result, page) = sign_in(&home, &strava, own, query);
        let error = result.expect_err(query);
        assert!(error.contains(reason) && !error.contains("hush"), "{error}");
        assert!(page.contains("400 Bad Request"), "{page}");
        assert!(!home.credentials().exists());
    }
}

#[test]
fn an_expired_token_is_renewed_and_its_replacement_kept() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let output = home
        .run(&strava, &["match"], "a\t2026-12-15T09:52:30\nb\t\n")
        .expect("match");
    assert!(
        output.starts_with("place\ta\t30.0105000\t31.0000000\t30.5\n"),
        "{output}"
    );
    assert!(
        output.contains("say\t1 more had no capture time."),
        "{output}"
    );
    let saved = fs::read_to_string(home.credentials()).expect("saved");
    assert!(saved.contains("refresh-2") && !saved.contains("refresh-1"));
    home.run(&strava, &["match"], "a\t2026-12-15T09:52:30\n")
        .expect("again");
    assert_eq!(strava.asked("POST /service/token"), 1);
    assert_eq!(
        strava.asked("/activities/8/"),
        0,
        "yoga has no route to read"
    );
}

#[test]
fn disconnecting_revokes_the_token_and_forgets_it() {
    for (app, at) in [(Value::Null, "/service"), (own_app(), "/oauth")] {
        let (home, strava) = (Home::signed_in_by(app), Strava::start());
        home.run(&strava, &["disconnect"], "").expect("disconnect");
        assert_eq!(strava.asked("\ntoken=refresh-2"), 1);
        assert_eq!(strava.asked(&format!("POST {at}/token ")), 1);
        assert_eq!(strava.asked(&format!("POST {at}/revoke ")), 1);
        assert!(!home.credentials().exists());
        let error = home.run(&strava, &["match"], "a\t2026-12-15T09:52:30\n");
        assert!(error.expect_err("signed out").contains("not connected"));
    }
}

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lightroom/photowalker.lrplugin")
}

/// Lightroom, with the plug-in installed at a path that needs quoting.
fn lightroom(home: &Home, strava: &Strava, photos: &str, answers: &str) -> Lua {
    let plugin = home.0.path().join("Ricky's plug-ins/photowalker.lrplugin");
    fs::create_dir_all(&plugin).expect("directory");
    for file in fs::read_dir(source()).expect("plug-in") {
        let file = file.expect("file");
        if file.path().extension().is_some_and(|kind| kind == "lua") {
            fs::copy(file.path(), plugin.join(file.file_name())).expect("copy");
        }
    }
    symlink(BINARY, plugin.join("photowalker")).expect("link");
    let temp = home.0.path().join("temp");
    fs::create_dir(&temp).expect("directory");

    let mut shell = Command::new("sh");
    home.settle(&mut shell, strava);
    let shell = Mutex::new(shell);
    let lua = Lua::new();
    let execute = lua
        .create_function(move |_, command: String| {
            let mut shell = shell.lock().expect("lock");
            let mut run = Command::new(shell.get_program());
            for (name, value) in shell.get_envs() {
                run.env(name, value.expect("set"));
            }
            shell.current_dir(".");
            Ok(run.arg("-c").arg(command).status()?.code())
        })
        .expect("function");
    let globals = lua.globals();
    globals.set("execute", execute).expect("set");
    globals.set("plugin", plugin.to_str()).expect("set");
    globals.set("temp", temp.to_str()).expect("set");
    lua.load(format!("photos, answers = {photos}, {answers}"))
        .exec()
        .expect("photos");
    lua.load(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/lightroom.lua"))
        .exec()
        .expect("sdk");
    lua
}

fn geotag(lua: &Lua, item: &str) -> String {
    lua.load(format!("dofile(plugin .. '/{item}.lua')"))
        .exec()
        .expect("geotag");
    lua.load("return table.concat(shown, '\\n')")
        .eval()
        .expect("shown")
}

fn latitude(lua: &Lua, photo: usize) -> Option<f64> {
    let photos: Table = lua.globals().get("photos").expect("photos");
    let photo: Table = photos.get(photo).expect("photo");
    let gps: Option<Table> = photo.get("gps").expect("gps");
    gps.map(|gps| gps.get("latitude").expect("latitude"))
}

#[test]
fn the_plug_in_geotags_the_photos_and_leaves_located_ones_alone() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let photos = "{
        { dateTimeOriginalISO8601 = '2026-12-15T07:52:00' },
        { dateTimeOriginalISO8601 = '2026-12-15T08:02:00', gps = { latitude = 1, longitude = 1 } },
        { dateTimeOriginalISO8601 = '2026-12-15T23:00:00' },
        {},
    }";
    let lua = lightroom(&home, &strava, photos, "{ 'ok' }");
    let shown = geotag(&lua, "FromStrava");
    assert_eq!(latitude(&lua, 1), Some(30.01), "{shown}");
    assert_eq!(latitude(&lua, 2), Some(1.0));
    assert_eq!(latitude(&lua, 3), None);
    assert!(
        shown.contains("1 of 2 photos") && shown.contains("Morning Walk"),
        "{shown}"
    );
    assert!(shown.contains("home's time zone"), "{shown}");
    assert!(shown.contains("1 already had a location"), "{shown}");
    let left = fs::read_dir(home.0.path().join("temp"))
        .expect("temp")
        .count();
    assert_eq!(left, 0, "temporary files were left behind");
}

const GPX: &str = r#"<gpx xmlns="http://www.topografix.com/GPX/1/1"><trk><trkseg>
    <trkpt lat="30.00" lon="31.2"><ele>20</ele><time>2026-12-15T07:42:00Z</time></trkpt>
    <trkpt lat="30.01" lon="31.2"><ele>30</ele><time>2026-12-15T07:43:00Z</time></trkpt>
    </trkseg></trk></gpx>"#;

/// A TIFF, which is what most raw files are too, that was taken at 09:42:30
/// by a clock the camera says was `offset` ahead of UTC.
fn photo(offset: &str) -> Vec<u8> {
    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        [
            &tag.to_be_bytes()[..],
            &kind.to_be_bytes(),
            &count.to_be_bytes(),
            &value.to_be_bytes(),
        ]
        .concat()
    };
    let mut file = b"MM\0\x2a\0\0\0\x08\0\x01".to_vec();
    file.extend(entry(0x8769, 4, 1, 26));
    file.extend([0, 0, 0, 0, 0, 2]);
    file.extend(entry(0x9003, 2, 20, 56));
    file.extend(entry(0x9011, 2, 7, 76));
    file.extend([0; 4]);
    file.extend(b"2026:12:15 09:42:30\0");
    file.extend(offset.as_bytes());
    file.resize(256, 0);
    file
}

/// Gives `photo` a first directory that names the camera.
fn by(camera: &str, mut photo: Vec<u8>) -> Vec<u8> {
    let exif = photo[10..22].to_vec();
    photo[4..8].copy_from_slice(&256_u32.to_be_bytes());
    let length = u32::try_from(camera.len() + 1).expect("short");
    photo.extend([0, 2, 1, 0x10, 0, 2]);
    photo.extend([length, 256 + 30].map(u32::to_be_bytes).concat());
    photo.extend([&exif[..], &[0; 4], camera.as_bytes(), &[0]].concat());
    photo
}

fn jpeg(tiff: &[u8]) -> Vec<u8> {
    let length = u16::try_from(tiff.len() + 8).expect("small");
    [
        b"\xff\xd8\xff\xe1",
        &length.to_be_bytes()[..],
        b"Exif\0\0",
        tiff,
        b"\xff\xda\0\x02picture\xff\xd9",
    ]
    .concat()
}

#[test]
fn the_plug_in_reads_the_clock_from_located_photos_too() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    // The first was on the walk by local time; the second would be by London's.
    let photos = "{
        { dateTimeOriginalISO8601 = '2026-12-15T09:52:00', gps = { latitude = 1, longitude = 1 } },
        { dateTimeOriginalISO8601 = '2026-12-15T07:52:00' },
    }";
    let lua = lightroom(&home, &strava, photos, "{ 'cancel' }");
    let shown = geotag(&lua, "FromStrava");
    assert_eq!(latitude(&lua, 2), None, "{shown}");
    assert!(shown.contains("No photo without a location"), "{shown}");
}

#[test]
fn the_plug_in_takes_track_files_and_needs_no_strava() {
    let (home, strava) = (Home::new(), Strava::start());
    let track = home.0.path().join("a walk.gpx");
    fs::write(&track, GPX).expect("track");
    let photos = "{ { dateTimeOriginalISO8601 = '2026-12-15T09:42:30' } }";
    let answers = format!("{{ {{ '{}' }}, 'ok' }}", track.display());
    let lua = lightroom(&home, &strava, photos, &answers);
    let shown = geotag(&lua, "FromFiles");
    assert_eq!(latitude(&lua, 1), Some(30.005), "{shown}");
    assert!(
        shown.contains("a walk.gpx") && shown.contains("the walk's local time"),
        "{shown}"
    );
    assert_eq!(strava.asked(""), 0);
}

#[test]
fn the_plug_in_learns_the_cameras_zone_from_the_photos_file() {
    let (home, strava) = (Home::new(), Strava::start());
    let track = home.0.path().join("walk.gpx");
    fs::write(&track, GPX.replace("T07:", "T14:")).expect("track");
    let file = home.0.path().join("1.orf");
    fs::write(&file, photo("-05:00")).expect("photo");
    let photos = format!(
        "{{ {{ dateTimeOriginalISO8601 = '2026-12-15T09:42:30', path = '{}' }} }}",
        file.display()
    );
    let answers = format!("{{ {{ '{}' }}, 'ok' }}", track.display());
    let lua = lightroom(&home, &strava, &photos, &answers);
    let shown = geotag(&lua, "FromFiles");
    assert_eq!(latitude(&lua, 1), Some(30.005), "{shown}");
    assert!(shown.contains("the camera recorded"), "{shown}");
}

#[test]
fn tag_writes_into_a_jpeg_and_beside_a_raw_file_and_only_once() {
    let (home, strava) = (Home::new(), Strava::start());
    let folder = home.0.path().join("photos");
    fs::create_dir_all(folder.join("raw")).expect("folder");
    let path = |name: &str| folder.join(name);
    let raw = photo("+02:00");
    fs::write(path("walk.gpx"), GPX).expect("track");
    fs::write(path("1.JPG"), jpeg(&raw)).expect("jpeg");
    fs::write(path("raw/2.NEF"), &raw).expect("raw");
    fs::write(path("raw/._2.NEF"), "not a photo").expect("litter");
    let (track, photos) = (path("walk.gpx"), folder.clone());
    let arguments = [
        "tag",
        "--track",
        track.to_str().expect("text"),
        photos.to_str().expect("text"),
    ];

    let dry = home
        .run(&strava, &[&arguments[..], &["-n"]].concat(), "")
        .expect("dry run");
    assert!(
        dry.contains("  1.JPG      09:42:30  30.00500, 31.20000\n")
            && dry.contains("nothing was written"),
        "{dry}"
    );
    assert_eq!(
        fs::read(path("1.JPG")).expect("jpeg"),
        jpeg(&raw),
        "a dry run wrote"
    );

    let output = home.run(&strava, &arguments, "").expect("tag");
    assert_eq!(
        output,
        "walk.gpx, 15 Dec 2026 09:42 to 09:43
  1.JPG      09:42:30  30.00500, 31.20000
  raw/2.NEF  09:42:30  30.00500, 31.20000

2 photos
    1  placed, in the file itself
    1  placed, in an .xmp file beside the raw

Camera clock read as the time zone the camera recorded.
"
    );
    let tagged = fs::read(path("1.JPG")).expect("jpeg");
    assert!(tagged.ends_with(b"picture\xff\xd9"));
    let taken = photowalker_core::photo::read(std::io::Cursor::new(tagged)).expect("read");
    assert!(taken.located);
    assert_eq!(
        fs::read(path("raw/2.NEF")).expect("raw"),
        raw,
        "a raw file was changed"
    );
    let sidecar = fs::read_to_string(path("raw/2.xmp")).expect("sidecar");
    assert!(sidecar.contains("30,0.300000N"), "{sidecar}");

    let again = home.run(&strava, &arguments, "").expect("again");
    assert!(again.contains("    2  already had a location"), "{again}");
    assert_eq!(
        fs::read_dir(&folder).expect("folder").count(),
        3,
        "a draft was left behind"
    );
}

#[test]
fn tag_links_to_the_walk_and_the_map_and_counts_every_photo_on_the_walk() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let path = |name: &str| home.0.path().join(name);
    fs::write(path("1.nef"), photo("+02:00")).expect("raw");
    fs::write(path("2.nef"), photo("+02:00")).expect("raw");
    let folder = home.0.path().to_str().expect("text").to_owned();
    let first = path("1.nef").to_str().expect("text").to_owned();
    home.run(&strava, &["tag", &first], "").expect("the first");

    let mut command = Command::new(BINARY);
    home.settle(&mut command, &strava);
    command.args(["tag", &folder]).env("CLICOLOR_FORCE", "1");
    let output = command.output().expect("run");
    let shown = String::from_utf8(output.stdout).expect("text");
    // The walk's own name has a tab in it.
    for part in [
        "Morning Walk",
        "View on Strava: \x1b[4mhttps://www.strava.com/activities/7",
        "\x1b]8;;file://",
        "\x1b]8;;https://www.openstreetmap.org/?mlat=30.000500&mlon=31.000000#map=18/30.000500/31.000000\x1b\\30.00050, 31.00000",
        "and 1 that already had a location",
        "    1  placed",
        "    1  already had a location",
    ] {
        assert!(shown.contains(part), "{part:?} is not in {shown:?}");
    }
}

#[test]
fn match_is_the_plug_ins_and_names_tag_to_anyone_else() {
    let (home, strava) = (Home::new(), Strava::start());
    let error = home
        .run(&strava, &["match", "."], "")
        .expect_err("a folder");
    assert!(error.contains("photowalker tag ."), "{error}");
    for listed in [
        &["--help"][..],
        &["completions", "zsh"],
        &["completions", "bash"],
    ] {
        let listed = home.run(&strava, listed, "").expect("list");
        assert!(!listed.contains("Lightroom plug-in"), "{listed}");
    }
}

#[test]
fn tag_adds_to_a_dng_and_replaces_a_jpeg_that_keeps_what_the_disk_knew_of_it() {
    let (home, strava) = (Home::new(), Strava::start());
    let path = |name: &str| home.0.path().join(name);
    fs::write(path("walk.gpx"), GPX).expect("track");
    fs::write(path("1.dng"), photo("+02:00")).expect("dng");
    fs::write(path("2.jpg"), jpeg(&photo("+02:00"))).expect("jpeg");
    let linked = path("1-linked.dng");
    fs::hard_link(path("1.dng"), &linked).expect("link");
    let ours = fs::Permissions::from_mode(0o640);
    fs::set_permissions(path("2.jpg"), ours).expect("permissions");
    let marked = xattr::set(path("2.jpg"), "user.colour", b"green").is_ok();
    #[cfg(target_os = "macos")]
    let made = {
        use std::os::macos::fs::FileTimesExt;
        let made = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
        let file = fs::File::options().write(true).open(path("2.jpg"));
        let times = fs::FileTimes::new().set_created(made);
        file.expect("open").set_times(times).expect("times");
        made
    };
    #[cfg(target_os = "macos")]
    let others = {
        let mut chmod = Command::new("/bin/chmod");
        let status = chmod.args(["+a", "everyone allow read"]).arg(path("2.jpg"));
        assert!(status.status().expect("chmod").success());
        exacl::getfacl(path("2.jpg"), None).expect("list")
    };
    let folder = home.0.path().to_str().expect("text").to_owned();
    let track = path("walk.gpx");
    let arguments = ["tag", &folder, "--track", track.to_str().expect("text")];
    home.run(&strava, &arguments, "").expect("tag");

    // The one file under both names, so it was not replaced.
    let dng = fs::read(&linked).expect("dng");
    assert_eq!(dng[8..256], photo("+02:00")[8..]);
    let taken = photowalker_core::photo::read(std::io::Cursor::new(dng));
    assert!(taken.expect("read").located);
    let jpeg = fs::metadata(path("2.jpg")).expect("jpeg");
    assert_eq!(jpeg.permissions().mode() & 0o777, 0o640);
    if marked {
        let mark = xattr::get(path("2.jpg"), "user.colour").expect("mark");
        assert_eq!(mark.as_deref(), Some(&b"green"[..]));
    }
    #[cfg(target_os = "macos")]
    {
        assert_eq!(jpeg.created().expect("made"), made);
        let kept = exacl::getfacl(path("2.jpg"), None).expect("list");
        assert!(!kept.is_empty() && kept == others);
    }
}

#[test]
fn tag_leaves_photos_alone_while_their_cameras_clock_is_in_doubt() {
    let (home, strava) = (Home::new(), Strava::start());
    let folder = home.0.path().join("photos");
    fs::create_dir(&folder).expect("folder");
    let track = home.0.path().join("walk.gpx");
    fs::write(&track, GPX).expect("track");
    // Neither camera records a zone. The phone is on the walk's local time, and
    // so is the camera in one photo; in two it is an hour ahead.
    for (name, camera, hour) in [
        ("1", "GR III", b"09"),
        ("2", "GR III", b"10"),
        ("3", "GR III", b"10"),
        ("4", "Phone", b"09"),
    ] {
        let mut raw = by(camera, photo("\0\0\0\0\0\0"));
        raw[67..69].copy_from_slice(hour);
        fs::write(folder.join(name).with_extension("arw"), raw).expect("raw");
    }
    let placed = || {
        let names = ["1", "2", "3", "4"].into_iter();
        let placed = |name: &&str| folder.join(name).with_extension("xmp").exists();
        names.filter(placed).collect::<Vec<_>>()
    };
    let (folder_name, track) = (folder.to_str().expect("text"), track.to_str());
    let arguments = ["tag", folder_name, "--track", track.expect("text")];
    let options = "1 photo is left alone, since the clock of GR III is in doubt. It may have been one of these, or something else that --clock and --fast can say. Look at the places with --dry-run first:\n  --camera 'GR III' --clock walk\n  --camera 'GR III' --clock walk --fast 1h";
    let looked = home.run(&strava, &[&arguments[..], &["-n"]].concat(), "");
    assert!(
        looked.as_ref().is_ok_and(|said| said.contains(options)),
        "{looked:?}"
    );
    assert!(placed().is_empty());
    let refused = home.run(&strava, &arguments, "").expect_err("in doubt");
    assert!(refused.contains(options), "{refused}");
    assert_eq!(placed(), ["4"]);
    let unknown = home.run(&strava, &[&arguments[..], &["--camera", "GR"]].concat(), "");
    let unknown = unknown.expect_err("no such camera");
    assert!(
        unknown.contains("No photo there is by GR. They are by GR III, Phone."),
        "{unknown}"
    );
    let told = ["--camera", "gr iii", "--clock", "walk", "--fast", "1h"];
    home.run(&strava, &[&arguments[..], &told].concat(), "")
        .expect("tag");
    assert_eq!(placed(), ["2", "3", "4"]);
}

#[test]
fn a_walk_is_asked_for_once_a_week_and_forgotten_on_leaving() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let place = || {
        let output = home.run(&strava, &["match"], "a\t2026-12-15T09:52:30\n");
        assert!(output.expect("match").contains("place\ta\t30.0"));
        strava.asked("/activities/7/streams")
    };
    assert_eq!((place(), place()), (1, 1));
    let cache = home.0.path().join("photowalker/cache");
    let kept = fs::read_dir(&cache).expect("cache").next();
    let kept = kept.expect("a walk").expect("entry").path();
    let mode = |path: &Path| fs::metadata(path).expect("mode").permissions().mode() & 0o777;
    assert_eq!((mode(&cache), mode(&kept)), (0o700, 0o600));

    let week = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    let file = fs::File::options().write(true).open(&kept).expect("open");
    file.set_modified(std::time::SystemTime::now() - week)
        .expect("age");
    assert_eq!((place(), place()), (2, 2));
    fs::write(&kept, "damaged").expect("damage");
    assert_eq!((place(), place()), (3, 3));

    home.run(&strava, &["disconnect"], "").expect("disconnect");
    assert!(!cache.exists());
}

#[test]
fn a_shell_can_complete_it() {
    let (home, strava) = (Home::new(), Strava::start());
    let zsh = home.run(&strava, &["completions", "zsh"], "").expect("zsh");
    assert!(zsh.starts_with("#compdef photowalker"), "{zsh}");
}

#[test]
fn tag_reports_a_file_it_cannot_tag_and_does_the_rest() {
    let (home, strava) = (Home::new(), Strava::start());
    let path = |name: &str| home.0.path().join(name).to_str().expect("text").to_owned();
    fs::write(path("walk.gpx"), GPX).expect("track");
    fs::write(path("1.jpg"), jpeg(&photo("+02:00"))).expect("jpeg");
    fs::write(path("2.heic"), "").expect("heic");
    let error = home
        .run(
            &strava,
            &[
                "tag",
                &path("1.jpg"),
                &path("2.heic"),
                "--track",
                &path("walk.gpx"),
            ],
            "",
        )
        .expect_err("one failed");
    assert!(
        error.contains("1 failed") && error.contains("2.heic"),
        "{error}"
    );
    let taken = photowalker_core::photo::read(fs::File::open(path("1.jpg")).expect("open"));
    assert!(taken.expect("read").located);
}

#[test]
fn tag_leaves_apps_libraries_alone_and_takes_a_time_corrected_in_a_sidecar() {
    let (home, strava) = (Home::new(), Strava::start());
    let folder = home.0.path().join("Pictures");
    let library = folder.join("Photos Library.photoslibrary");
    fs::create_dir_all(&library).expect("folder");
    fs::write(library.join("1.jpg"), jpeg(&photo("+02:00"))).expect("jpeg");
    // An hour out in the camera, and put right in Lightroom.
    let mut wrong = photo("+02:00");
    let hour = wrong
        .windows(5)
        .position(|text| text == b"09:42")
        .expect("time");
    wrong[hour + 1] = b'8';
    fs::write(folder.join("2.nef"), wrong).expect("raw");
    let sidecar = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
        xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about=""
        xmlns:exif="http://ns.adobe.com/exif/1.0/" exif:DateTimeOriginal="2026-12-15T09:42:30.00"/>
        </rdf:RDF></x:xmpmeta>"#;
    fs::write(folder.join("2.xmp"), sidecar).expect("sidecar");
    let track = home.0.path().join("walk.gpx");
    fs::write(&track, GPX).expect("track");
    let arguments = [
        "tag",
        folder.to_str().expect("text"),
        "--track",
        track.to_str().expect("text"),
    ];
    let output = home.run(&strava, &arguments, "").expect("tag");
    assert!(
        output.contains("    1  placed, in an .xmp file"),
        "{output}"
    );
    let named = [
        "tag",
        library.to_str().expect("text"),
        "--track",
        track.to_str().expect("text"),
    ];
    let error = home.run(&strava, &named, "").expect_err("a library");
    assert!(error.contains("belongs to an app"), "{error}");
    let written = fs::read_to_string(folder.join("2.xmp")).expect("sidecar");
    assert!(written.contains("30,0.300000N"), "{written}");
}

#[test]
fn tag_takes_a_bare_name_and_never_writes_over_a_link_that_leads_nowhere() {
    let (home, strava) = (Home::new(), Strava::start());
    let folder = home.0.path();
    fs::write(folder.join("walk.gpx"), GPX).expect("track");
    for name in ["1.nef", "2.nef"] {
        fs::write(folder.join(name), photo("+02:00")).expect("raw");
    }
    std::os::unix::fs::symlink("/nowhere/2.xmp", folder.join("2.xmp")).expect("link");
    let mut command = Command::new(env!("CARGO_BIN_EXE_photowalker"));
    command.args(["tag", "1.nef", "2.nef", "--track", "walk.gpx"]);
    home.settle(&mut command, &strava);
    let output = command.current_dir(folder).output().expect("run");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(
        errors.contains("1 failed") && errors.contains("following the link"),
        "{errors}"
    );
    assert!(folder.join("1.xmp").is_file());
    assert!(folder.join("2.xmp").is_symlink());
}

#[test]
fn cancelling_changes_nothing_and_adjusting_tries_again() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let photos = "{ { dateTimeOriginalISO8601 = '2026-12-15T09:52:00' } }";
    let answers = "{ 'other', { clock = '+02:00', fast = 120 }, 'cancel' }";
    let lua = lightroom(&home, &strava, photos, answers);
    let shown = geotag(&lua, "FromStrava");
    assert_eq!(latitude(&lua, 1), None);
    assert!(
        shown.contains("the walk's local time") && shown.contains("UTC+02"),
        "{shown}"
    );
}

#[test]
fn a_location_added_by_hand_during_the_search_is_kept() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let photos = "{ { dateTimeOriginalISO8601 = '2026-12-15T09:52:00' } }";
    let answers = "{ function() photos[1].gps = { latitude = 1, longitude = 1 } return 'ok' end }";
    let lua = lightroom(&home, &strava, photos, answers);
    geotag(&lua, "FromStrava");
    assert_eq!(latitude(&lua, 1), Some(1.0));
}

#[test]
fn a_correction_is_used_after_the_field_was_once_left_empty() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let photos = "{ { dateTimeOriginalISO8601 = '2026-12-15T09:52:00' } }";
    // An empty table changes nothing; `false` stands for an emptied field.
    let answers = "{ 'other', { fast = false }, 'other', { fast = 120 }, 'cancel' }";
    let lua = lightroom(&home, &strava, photos, answers);
    let shown = geotag(&lua, "FromStrava");
    assert!(shown.contains("2m fast"), "{shown}");
}

#[test]
fn home_is_where_strava_was_first_connected_or_what_is_said() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let mut saved: Value =
        serde_json::from_slice(&fs::read(home.credentials()).expect("read")).expect("json");
    saved["home"] = "America/New_York".into();
    fs::write(home.credentials(), saved.to_string()).expect("write");
    // 07:52 UTC, by a clock left in New York.
    let photo = "a\t2026-12-15T02:52:00\n";
    let output = home.run(&strava, &["match"], photo).expect("match");
    assert!(
        output.contains("place\ta") && output.contains("home's time zone"),
        "{output}"
    );
    let told = ["match", "--home", "Asia/Tokyo"];
    let output = home
        .run(&strava, &told, "a\t2026-12-15T16:52:00\n")
        .expect("match");
    assert!(output.contains("place\ta"), "{output}");
}

#[test]
fn a_damaged_sign_in_is_still_deleted() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    fs::write(home.credentials(), "{\"app\": {\"client_secret\"").expect("damage");
    let error = home.run(&strava, &["disconnect"], "").expect_err("damaged");
    assert!(error.contains("remove it at strava.com"), "{error}");
    assert!(!home.credentials().exists());
}

#[test]
fn an_app_of_ones_own_needs_its_secret() {
    let (home, strava) = (Home::new(), Strava::start());
    let error = home.run(&strava, &["connect", "--own-app"], "12\n\n");
    assert_eq!(
        error.expect_err("missing"),
        "the client secret is missing\n"
    );
}

#[test]
fn the_plug_in_passes_on_why_it_failed() {
    let (home, strava) = (Home::new(), Strava::start());
    let photos = "{ { dateTimeOriginalISO8601 = '2026-12-15T09:52:00' } }";
    let lua = lightroom(&home, &strava, photos, "{}");
    assert!(geotag(&lua, "FromStrava").contains("Plug-in Manager"));
    fs::create_dir(home.0.path().join("photowalker")).expect("directory");
    fs::write(home.credentials(), "{").expect("damage");
    lua.load("press('Disconnect', {})").exec().expect("press");
    let shown: String = lua.load("return shown[#shown]").eval().expect("shown");
    assert!(shown.contains("remove it at strava.com"), "{shown}");
}

/// As far as the service, which is not there: any further and it would open a
/// browser.
#[test]
fn the_panel_connects() {
    let gone = Strava {
        url: "http://127.0.0.1:1".into(),
        requests: Arc::default(),
    };
    let home = Home::new();
    let lua = lightroom(&home, &gone, "{}", "{}");
    let status: String = lua
        .load("return press('Connect', {})")
        .eval()
        .expect("press");
    assert_eq!(status, "Not connected");
    let shown: String = lua.load("return shown[#shown]").eval().expect("shown");
    assert!(shown.contains("cannot reach photowalker's"), "{shown}");
}

#[test]
fn the_panel_disconnects() {
    let (home, strava) = (Home::signed_in(), Strava::start());
    let lua = lightroom(&home, &strava, "{}", "{}");
    let status: String = lua
        .load("return press('Disconnect', {})")
        .eval()
        .expect("press");
    assert_eq!(status, "Not connected");
    assert!(!home.credentials().exists());
}

#[test]
fn the_plug_in_and_the_program_are_one_version() {
    let lua = Lua::new();
    let info = source().join("Info.lua");
    let info: Table = lua.load(info).eval().expect("Info.lua");
    let version: Table = info.get("VERSION").expect("VERSION");
    let part = |name: &str| version.get::<u32>(name).expect("part");
    assert_eq!(
        format!("{}.{}.{}", part("major"), part("minor"), part("revision")),
        env!("CARGO_PKG_VERSION")
    );
}
