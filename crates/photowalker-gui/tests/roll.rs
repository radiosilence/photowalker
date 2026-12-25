//! Photos opened, placed by a track file and written, as the app does it.
//! Nothing here signs in to Strava or reads the user's own settings.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use gpui::{AppContext, Entity, TestAppContext, TestBackgroundExecutorExt};
use photowalker::files;
use photowalker_core::matching::Setting;
use photowalker_gui::{
    account::Account,
    prefs::Prefs,
    roll::{Kind, Match, Phase, Roll, STRAVA, Writing},
};

mod common;

const START: &str = "2026-06-13T08:30:00Z";
const FROM: (f64, f64) = (51.5353, -0.0637);

/// Six photos on a walk, a minute into it and every ten after; one from the
/// evening, and a file that is no photo.
fn furnish(folder: &Path) {
    let photo = |name: &str, wall: &str| {
        let shot = common::Shot {
            name,
            camera: "X-T5",
            wall,
            zone: None,
        };
        common::photo(folder, &shot);
    };
    for step in 0..6 {
        let minutes = 31 + step * 10;
        let wall = format!("2026:06:13 {:02}:{:02}:00", 9 + minutes / 60, minutes % 60);
        photo(&format!("DSCF100{step}.JPG"), &wall);
    }
    photo("DSCF1009.JPG", "2026:06:13 21:14:09");
    fs::write(folder.join("broken.jpg"), "not a photo").expect("a file");
    let walk = common::gpx(START, &common::points(60, FROM));
    fs::write(folder.join("walk.gpx"), walk).expect("a walk");
}

/// Waits for work on other threads, which the test's clock knows nothing of.
fn until(cx: &mut TestAppContext, roll: &Entity<Roll>, done: impl Fn(&Roll) -> bool) {
    let began = Instant::now();
    while !cx.update(|cx| done(roll.read(cx))) {
        assert!(began.elapsed() < Duration::from_secs(30), "it never came");
        std::thread::sleep(Duration::from_millis(5));
        cx.run_until_parked();
    }
}

fn found(roll: &Roll) -> bool {
    matches!(roll.phase, Phase::Ready)
        && matches!(roll.found, Match::Found(_))
        && !roll.is_looking()
}

/// The folder opened, and its photos placed by the walk in it.
fn open(cx: &mut TestAppContext, folder: &Path) -> Entity<Roll> {
    furnish(folder);
    // The work is done on threads of its own, which wake the test's.
    cx.executor().allow_parking();
    let roll = cx.update(|cx| {
        cx.set_global(Prefs {
            home: Some("Europe/London".into()),
            ..Prefs::default()
        });
        let account = cx.new(|_| Account::default());
        cx.new(|cx| Roll::new(account, cx))
    });
    let (photos, track) = (folder.to_owned(), folder.join("walk.gpx"));
    cx.update(|cx| {
        roll.update(cx, |roll, cx| {
            roll.set(cx, |roll| {
                roll.by_files = true;
                roll.tracks = vec![track];
            });
            roll.open(vec![photos], cx);
        });
    });
    until(cx, &roll, found);
    roll
}

#[gpui::test]
fn photos_that_are_ticked_and_on_the_walk_are_written_and_no_others(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("folder");
    let roll = open(cx, folder.path());
    cx.update(|cx| {
        let roll = roll.read(cx);
        let groups = roll.groups.iter().map(|group| {
            let names = group
                .shots
                .iter()
                .map(|shot| roll.shots[*shot].name.clone());
            (group.kind, names.collect::<Vec<_>>())
        });
        let groups: Vec<_> = groups.collect();
        assert_eq!(groups.len(), 3, "{groups:?}");
        assert_eq!(groups[0].0, Kind::Walk(0));
        assert_eq!(groups[0].1.len(), 6);
        assert_eq!(groups[1], (Kind::Away, vec!["DSCF1009.JPG".into()]));
        assert_eq!(groups[2], (Kind::Damaged, vec!["broken.jpg".into()]));
        let tally = roll.tally();
        assert_eq!((tally.picked, tally.ready, tally.tagged), (8, 6, 0));
    });

    let read = |name: &str| fs::read(folder.path().join(name)).expect("a file");
    let left = ["DSCF1002.JPG", "DSCF1009.JPG", "broken.jpg"];
    let before = left.map(read);
    cx.update(|cx| {
        roll.update(cx, |roll, cx| {
            roll.pick(cx, |_, shot| shot.name != "DSCF1002.JPG");
            roll.tag(cx);
        });
    });
    until(cx, &roll, |roll| {
        roll.run.as_ref().is_some_and(|run| run.over)
    });
    assert_eq!(left.map(read), before);
    cx.update(|cx| {
        let roll = roll.read(cx);
        let run = roll.run.as_ref().expect("a run");
        assert_eq!((run.total, run.done, run.failed), (5, 5, 0));
        let done = roll
            .shots
            .iter()
            .filter(|shot| shot.writing == Writing::Done);
        assert_eq!(done.count(), 5);
        assert_eq!(roll.tally().ready, 0);
    });
    // The fourth, 31 minutes in.
    let taken = files::read(&folder.path().join("DSCF1003.JPG")).expect("a photo");
    let place = taken.place.expect("a place");
    let (_, latitude, longitude) = common::points(60, FROM)[62];
    assert!((place.latitude - latitude).abs() < 1e-5, "{place:?}");
    assert!((place.longitude - longitude).abs() < 1e-5, "{place:?}");
}

#[gpui::test]
fn what_changes_while_photos_are_written_is_gone_by_afterwards(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("folder");
    let roll = open(cx, folder.path());
    let camera = Some("X-T5".to_owned());
    let fast = Setting {
        fast_ms: 1000,
        ..Setting::default()
    };
    cx.update(|cx| {
        roll.update(cx, |roll, cx| {
            roll.tag(cx);
            roll.set_camera(camera.clone(), Some(fast.clone()), cx);
        });
        cx.global_mut::<Prefs>().home = Some("Africa/Cairo".into());
    });
    // The run is told of only once it is over, and then looked past.
    until(cx, &roll, |roll| roll.run.is_none() && found(roll));
    cx.update(|cx| {
        let roll = roll.read(cx);
        assert_eq!(roll.tally().tagged, 6);
        assert!(roll.shots.iter().all(|shot| shot.writing == Writing::No));
        assert_eq!(roll.home(cx).iana_name(), Some("Africa/Cairo"));
        assert_eq!(roll.matching.cameras.get(&camera), Some(&fast));
    });
}

#[gpui::test]
fn files_wait_for_nothing_strava_is_doing(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("folder");
    let _asking = STRAVA.lock();
    open(cx, folder.path());
}

#[gpui::test]
fn leave_to_replace_places_is_for_the_photos_it_was_given_for(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("folder");
    let roll = open(cx, folder.path());
    let camera = Some("X-T5".to_owned());
    let paths = vec![folder.path().to_owned()];
    cx.update(|cx| {
        roll.update(cx, |roll, cx| {
            roll.set(cx, |roll| {
                roll.replace = true;
                let fast_ms = 3_600_000;
                let fast = Setting {
                    fast_ms,
                    ..Setting::default()
                };
                roll.matching.cameras.insert(camera, fast);
            });
            roll.open(paths, cx);
        });
    });
    until(cx, &roll, found);
    cx.update(|cx| {
        let roll = roll.read(cx);
        assert!(!roll.replace && roll.matching.cameras.is_empty());
    });
}
