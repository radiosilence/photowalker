//! Draws a page offscreen, dark and light side by side, into a PNG, on photos
//! and walks that are made up. A stand-in answers for Strava and for
//! OpenStreetMap, so nothing is contacted, and nothing of the user's is read.
//!
//! cargo run -p photowalker-gui --profile gui-dev --example shot -- target/shot.png [page] [--phone] [--size w,h] [--click x,y] [--scroll x,y,dy]
//!
//! The pages: `welcome`, `maps`, `home`, `start`, `photos`, `alone` (photos with
//! no walks), `tagged` (once they are written), `options`, `settings`.

use std::{
    error::Error,
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{AppContext, TestAppContext, px, size};
use image::{Rgba, RgbaImage};
use koan_kit::theme;
use photowalker_gui::{
    prefs::Prefs,
    roll::{Match, Phase},
    shell::{Page, Shell},
};

#[path = "../tests/common/mod.rs"]
mod common;

/// Two walks: when each began in UTC, how far its local time was ahead, how
/// long it was, and where.
type Walk = (
    u64,
    &'static str,
    &'static str,
    &'static str,
    i64,
    u32,
    (f64, f64),
);
const WALKS: [Walk; 2] = [
    (
        11,
        "Regent's Canal to Victoria Park",
        "Walk",
        "2026-06-13T08:30:00Z",
        1,
        95,
        (51.5353, -0.0637),
    ),
    (
        12,
        "Philopappos and the Agora",
        "Hike",
        "2026-06-20T07:10:00Z",
        3,
        140,
        (37.9670, 23.7207),
    ),
];

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if std::env::var_os("PHOTOWALKER_DIR").is_some() {
        return draw(args);
    }
    // The app reads these from its environment, so it is run in one.
    let folder = tempfile::tempdir()?;
    let page = args.get(1).map_or("photos", String::as_str);
    furnish(folder.path(), page)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let server = format!("http://{}", listener.local_addr()?);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || drop(answer(stream)));
        }
    });
    let mut child = Command::new(std::env::current_exe()?);
    child
        .args(&args)
        .env("PHOTOWALKER_DIR", folder.path())
        .env("PHOTOWALKER_VOLUMES", folder.path().join("disks"))
        .env("PHOTOWALKER_STRAVA", &server)
        .env("PHOTOWALKER_MAPS", format!("{server}/tiles"));
    if args.iter().any(|arg| arg == "--phone") {
        child.env("PHOTOWALKER_PHONE", "1");
    }
    let status = child.status()?;
    std::process::exit(status.code().unwrap_or(1));
}

fn furnish(folder: &Path, page: &str) -> Result<(), Box<dyn Error>> {
    let photos = folder.join("X-T5");
    fs::create_dir(&photos)?;
    fs::create_dir_all(folder.join("disks/X-T5/DCIM"))?;
    fs::create_dir_all(folder.join("disks/Backup"))?;
    let clock = |start: &str, minutes: u32, ahead: i64| {
        let start: jiff::Timestamp = start.parse().expect("a time");
        let at = start + jiff::SignedDuration::from_mins(i64::from(minutes) + ahead * 60);
        at.strftime("%Y:%m:%d %H:%M:%S").to_string()
    };
    for (index, (.., start, ahead, length, _)) in WALKS.iter().enumerate() {
        for step in 0..14 {
            let wall = clock(start, step * length / 14 + 2, *ahead);
            let name = format!("DSCF{}{:03}.JPG", index + 1, step * 3 + 1);
            common::photo(
                &photos,
                &common::Shot {
                    name: &name,
                    camera: "X-T5",
                    wall: &wall,
                    zone: None,
                },
            );
        }
    }
    // A second camera, whose times are the start of the walk by its local time
    // and the end of it by London's.
    for step in 0..3 {
        let wall = clock(WALKS[1].3, 4 + step * 6, 3);
        common::photo(
            &photos,
            &common::Shot {
                name: &format!("R{:07}.JPG", 211 + step),
                camera: "RICOH GR III",
                wall: &wall,
                zone: None,
            },
        );
    }
    let wall = "2026:06:16 21:14:09";
    common::photo(
        &photos,
        &common::Shot {
            name: "DSCF1900.JPG",
            camera: "X-T5",
            wall,
            zone: None,
        },
    );
    fs::write(photos.join("DSCF1901.JPG"), "not a photo")?;
    if !matches!(page, "welcome" | "alone") {
        let credentials = r#"{"app":null,"tokens":{"access":"a","refresh":"r","expires_at":9999999999},"name":"Sam","home":"Europe/London"}"#;
        fs::write(folder.join("credentials.json"), credentials)?;
    }
    let prefs = Prefs {
        maps: page != "alone",
        home: Some("Europe/London".into()),
        recent: ["Athens", "Lisbon"]
            .map(|name| format!("/Users/sam/Pictures/{name}").into())
            .into(),
        ..Prefs::default()
    };
    fs::write(folder.join("app.json"), serde_json::to_vec(&prefs)?)?;
    Ok(())
}

fn answer(mut stream: TcpStream) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let request = lines.next().unwrap_or(Ok(String::new()))?;
    for line in lines {
        if line?.is_empty() {
            break;
        }
    }
    let path = request.split(' ').nth(1).unwrap_or_default();
    let (kind, body) = if let Some(piece) = path.strip_prefix("/tiles/") {
        ("image/png", tile(piece))
    } else if path.contains("/streams") {
        let walk = WALKS
            .iter()
            .find(|walk| path.contains(&format!("/{}/", walk.0)));
        let points = walk.map(|walk| common::points(walk.5, walk.6));
        ("application/json", streams(&points.unwrap_or_default()))
    } else if path.contains("page=1&") {
        ("application/json", activities())
    } else {
        ("application/json", b"[]".to_vec())
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

fn activities() -> Vec<u8> {
    let walks: Vec<_> = WALKS
        .iter()
        .map(|(id, name, sport, start, ahead, minutes, from)| {
            let local: jiff::Timestamp = start.parse().expect("a time");
            let local = local + jiff::SignedDuration::from_hours(*ahead);
            serde_json::json!({
                "id": id, "name": name, "sport_type": sport,
                "distance": f64::from(*minutes) * 74.0,
                "start_date": start, "start_date_local": local.to_string(),
                "elapsed_time": minutes * 60, "start_latlng": [from.0, from.1],
            })
        })
        .collect();
    serde_json::to_vec(&walks).unwrap_or_default()
}

fn streams(points: &[(u32, f64, f64)]) -> Vec<u8> {
    let times: Vec<_> = points.iter().map(|point| point.0).collect();
    let places: Vec<_> = points.iter().map(|point| [point.1, point.2]).collect();
    let heights = vec![20.0; points.len()];
    serde_json::to_vec(&serde_json::json!({
        "time": {"data": times}, "latlng": {"data": places}, "altitude": {"data": heights},
    }))
    .unwrap_or_default()
}

/// Something like streets.
fn tile(piece: &str) -> Vec<u8> {
    let seed = piece.bytes().map(u32::from).sum::<u32>();
    let picture = RgbaImage::from_fn(256, 256, |x, y| {
        let street = (x + y / 3) % 64 < 5 || (y + seed % 40) % 80 < 6;
        let park = x > 150 && y > 120 && seed.is_multiple_of(2);
        Rgba(match (street, park) {
            (true, _) => [255, 255, 255, 255],
            (_, true) => [200, 225, 190, 255],
            _ => [232, 228, 218, 255],
        })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    let written = picture.write_to(&mut out, image::ImageFormat::Png);
    written.map(|()| out.into_inner()).unwrap_or_default()
}

fn draw(args: Vec<String>) -> Result<(), Box<dyn Error>> {
    let mut inputs = Vec::new();
    let mut rest = Vec::new();
    let mut phone = false;
    let (mut width, mut height) = (1100.0, 780.0);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut numbers = || -> Vec<f32> {
            let list = args.next().unwrap_or_default();
            list.split(',').filter_map(|n| n.parse().ok()).collect()
        };
        match arg.as_str() {
            "--phone" => (phone, width, height) = (true, 390.0, 844.0),
            "--size" => {
                if let [w, h] = numbers()[..] {
                    (width, height) = (w, h);
                }
            }
            "--click" => inputs.push((true, numbers())),
            "--scroll" => inputs.push((false, numbers())),
            _ => rest.push(arg),
        }
    }
    let out = rest.first().cloned().unwrap_or("target/shot.png".into());
    let page = rest.get(1).cloned().unwrap_or("photos".into());
    let photos = PathBuf::from(std::env::var("PHOTOWALKER_DIR")?).join("X-T5");

    let mut cx = TestAppContext::builder()
        .with_text_system(gpui_platform::current_platform(true).text_system())
        .with_assets(Arc::new(theme::icons::Assets))
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    cx.update(|cx| {
        theme::init(cx);
        theme::KoanTheme::set_touch(phone, cx);
        cx.set_global(Prefs::load());
    });
    let mut shots = Vec::new();
    for dark in [true, false] {
        let mut shell = None;
        let window = cx.open_headless_window(size(px(width), px(height)), |window, cx| {
            let made = cx.new(|cx| Shell::new(window, cx));
            shell = Some(made.clone());
            koan_kit::components::host(made, window, cx)
        })?;
        let shell = shell.ok_or("no window")?;
        cx.update_window(window.into(), |_, window, cx| {
            theme::pin_appearance(Some(dark), window, cx);
        })?;
        let opens = matches!(page.as_str(), "photos" | "alone" | "tagged" | "options");
        settle(&mut cx, |cx| {
            let account = shell.read(cx).account.read(cx);
            !matches!(account.state, photowalker_gui::account::State::Looking)
        });
        cx.update(|cx| {
            shell.update(cx, |shell, cx| match page.as_str() {
                "welcome" => shell.show(Page::Welcome, cx),
                "maps" | "home" => {
                    let step = if page == "maps" { 1 } else { 2 };
                    shell.welcome.update(cx, |welcome, cx| welcome.go(step, cx));
                    shell.show(Page::Welcome, cx);
                }
                "settings" => shell.show(Page::Settings, cx),
                "start" => shell.show(Page::Start, cx),
                _ => shell.open(vec![photos.clone()], cx),
            });
        });
        if opens {
            settle(&mut cx, |cx| {
                let roll = shell.read(cx).roll.read(cx);
                let found = match roll.found {
                    Match::Found(_) | Match::Failed(_) => true,
                    Match::Nothing => page == "alone",
                    Match::Looking(_) => false,
                };
                matches!(roll.phase, Phase::Ready) && !roll.shots.is_empty() && found
            });
        }
        if page == "tagged" {
            cx.update(|cx| {
                let roll = shell.read(cx).roll.clone();
                roll.update(cx, |roll, cx| roll.tag(cx));
            });
            settle(&mut cx, |cx| {
                let roll = shell.read(cx).roll.read(cx);
                roll.run.as_ref().is_some_and(|run| run.over)
            });
        }
        if page == "options" {
            cx.update_window(window.into(), |_, window, cx| {
                let photos = shell.read(cx).photos.clone();
                photos.update(cx, |photos, cx| photos.show_options(window, cx));
            })?;
        }
        frames(&mut cx, window.into(), 12)?;
        for (click, at) in &inputs {
            let [x, y, rest @ ..] = at.as_slice() else {
                continue;
            };
            let position = gpui::point(px(*x), px(*y));
            let events = if *click {
                vec![
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position,
                        button: gpui::MouseButton::Left,
                        modifiers: Default::default(),
                        click_count: 1,
                        first_mouse: false,
                    }),
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        position,
                        button: gpui::MouseButton::Left,
                        modifiers: Default::default(),
                        click_count: 1,
                    }),
                ]
            } else {
                let down = rest.first().copied().unwrap_or(400.0);
                vec![
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position,
                        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-down))),
                        ..Default::default()
                    }),
                ]
            };
            for event in events {
                cx.update_window(window.into(), |_, window, cx| {
                    window.dispatch_event(event, cx);
                })?;
                cx.run_until_parked_with_frame();
            }
            cx.advance_clock(Duration::from_secs(1));
            frames(&mut cx, window.into(), 8)?;
        }
        shots.push(koan_kit::rgba(cx.capture_screenshot(window.into())?));
        cx.update(koan_kit::components::sheet::close);
    }
    let (w, h) = (shots[0].width(), shots[0].height());
    let mut sheet = RgbaImage::new(w * 2, h);
    for (index, shot) in shots.iter().enumerate() {
        let left = i64::from(index as u32 * w);
        image::imageops::replace(&mut sheet, shot, left, 0);
    }
    sheet.save(&out)?;
    println!("{out}");
    Ok(())
}

/// Draws a few times, leaving the pictures between them time to be read.
fn frames(
    cx: &mut TestAppContext,
    window: gpui::AnyWindowHandle,
    count: usize,
) -> Result<(), Box<dyn Error>> {
    for _ in 0..count {
        cx.update_window(window, |_, window, _| window.refresh())?;
        cx.run_until_parked_with_frame();
        std::thread::sleep(Duration::from_millis(60));
    }
    Ok(())
}

/// Waits for work on other threads, which the test's clock knows nothing of.
fn settle(cx: &mut TestAppContext, done: impl Fn(&gpui::App) -> bool) {
    let began = Instant::now();
    while !cx.update(|cx| done(cx)) && began.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}
