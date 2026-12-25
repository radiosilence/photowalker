//! The photos that are open: what each says of itself, which are chosen, the
//! walks they were taken on, and writing their places.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::ControlFlow,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::{
    StreamExt,
    channel::{mpsc, oneshot},
};
use jiff::{
    SignedDuration,
    civil::DateTime,
    tz::{Offset, TimeZone},
};
use koan_kit::app::*;
use photowalker::{
    credentials::NotConnected,
    files,
    walks::{Doing, Listed, Matched, Matching, home},
};
use photowalker_core::{
    clock::Clock,
    matching::{Photo, Reading, Setting, Walk},
    photo::Taken,
    track::Place,
};
use rayon::prelude::*;

use crate::{
    account::{Account, Changed},
    prefs::Prefs,
    volumes,
    work::{caught, off},
};

/// Held while Strava is spoken to. Two renewals of one sign-in at once would
/// lose it, since each makes the other's refresh token worthless.
pub static STRAVA: Mutex<()> = Mutex::new(());

const BAD_PHOTO: &str = "photowalker failed on this photo";
const BAD_WALKS: &str = "photowalker failed on these walks";

pub struct Shot {
    pub path: PathBuf,
    pub name: SharedString,
    pub taken: Result<Taken, SharedString>,
    pub picked: bool,
    pub writing: Writing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Writing {
    #[default]
    No,
    Waiting,
    Now,
    Done,
    Failed(SharedString),
}

impl Shot {
    pub fn located(&self) -> bool {
        self.taken.as_ref().is_ok_and(|taken| taken.located)
    }
}

/// Where a photo is on a walk.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub walk: usize,
    /// None for one that has a place already and keeps it.
    pub place: Option<Place>,
    /// When it was taken, by its camera's clock as that was read.
    pub at: Option<i64>,
    /// Its camera's clock could be read another way.
    pub doubted: bool,
}

/// Photos shown under one heading.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub kind: Kind,
    pub shots: Vec<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Nothing has been matched yet.
    All,
    /// By its position in what was matched.
    Walk(usize),
    /// Their walk could not be read.
    Unread,
    /// Taken while no walk was being recorded.
    Away,
    /// Tagged already, and on no walk that was found.
    Tagged,
    Undated,
    Damaged,
}

pub enum Phase {
    Finding,
    Reading { read: usize, of: usize },
    Ready,
}

pub enum Match {
    /// There is nothing to match by: neither Strava nor a file.
    Nothing,
    Looking(SharedString),
    Found(Box<Found>),
    Failed(SharedString),
}

pub struct Found {
    pub matched: Matched,
    pub spots: BTreeMap<usize, Spot>,
    /// The shot each photo that was asked about is.
    asked: Vec<usize>,
}

/// What the page counts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tally {
    pub picked: usize,
    pub tagged: usize,
    /// Those that would be written now.
    pub ready: usize,
    /// Chosen and placed, with a clock in doubt.
    pub doubted: usize,
}

/// Photos being written.
pub struct Run {
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    wanted: Arc<AtomicBool>,
    pub over: bool,
    /// Ends when the last photo begun is whole.
    whole: Option<oneshot::Receiver<()>>,
}

impl Run {
    pub fn stopping(&self) -> bool {
        !self.wanted.load(Ordering::Relaxed)
    }
}

pub struct Roll {
    pub title: SharedString,
    pub paths: Vec<PathBuf>,
    pub shots: Vec<Shot>,
    pub phase: Phase,
    /// What could not be opened while looking for photos.
    pub missed: Vec<String>,
    /// Go by `tracks` instead of Strava.
    pub by_files: bool,
    pub tracks: Vec<PathBuf>,
    /// Its own tracks are left empty until it is asked.
    pub matching: Matching,
    /// Replace the places photos have already.
    pub replace: bool,
    pub found: Match,
    pub groups: Vec<Group>,
    pub run: Option<Run>,
    listed: Arc<Mutex<Listed>>,
    /// Something changed what photos are placed by while they were written.
    stale: bool,
    /// The app quits once the photos begun are whole.
    leaving: bool,
    account: Entity<Account>,
    /// Cleared when what is being matched is no longer wanted.
    wanted: Arc<AtomicBool>,
    reading: Option<Task<()>>,
    looking: Option<Task<()>>,
    writing: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

enum Wrote {
    Begun(usize),
    Done(usize, Result<Taken, SharedString>),
    Skipped(usize),
}

impl Roll {
    pub fn new(account: Entity<Account>, cx: &mut Context<Self>) -> Self {
        let changed = cx.subscribe(&account, |this, _, _: &Changed, cx| {
            this.listed = Arc::default();
            if !this.by_files && !this.is_writing() {
                this.found = Match::Nothing;
            }
            this.look(cx);
        });
        let mut home = cx.global::<Prefs>().home.clone();
        let moved = cx.observe_global::<Prefs>(move |this, cx| {
            let now = &cx.global::<Prefs>().home;
            if home != *now {
                home.clone_from(now);
                this.look(cx);
            }
        });
        // The system can end the app without asking it, and gives it a moment.
        let ended = cx.on_app_quit(|this, _| {
            let run = this.run.as_mut().filter(|run| !run.over);
            let whole = run.and_then(|run| {
                run.wanted.store(false, Ordering::Relaxed);
                run.whole.take()
            });
            async move {
                if let Some(whole) = whole {
                    let _ = whole.await;
                }
            }
        });
        Self {
            title: SharedString::default(),
            paths: Vec::new(),
            shots: Vec::new(),
            phase: Phase::Ready,
            missed: Vec::new(),
            by_files: false,
            tracks: Vec::new(),
            matching: Matching::default(),
            replace: false,
            found: Match::Nothing,
            groups: Vec::new(),
            run: None,
            listed: Arc::default(),
            stale: false,
            leaving: false,
            account,
            wanted: Arc::default(),
            reading: None,
            looking: None,
            writing: None,
            _subscriptions: [changed, moved, ended],
        }
    }

    /// Finds and reads the photos named, and those in any folder named. What
    /// was said of the last roll's cameras goes with it, as does leave to
    /// replace places. Strava is asked again, since a watch may have synced.
    pub fn open(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.is_writing() {
            return;
        }
        self.wanted.store(false, Ordering::Relaxed);
        self.looking = None;
        self.title = match paths.as_slice() {
            [one] => volumes::title(one).into(),
            several => format!("{} photos and folders", several.len()).into(),
        };
        self.paths = paths.clone();
        self.shots = Vec::new();
        self.missed = Vec::new();
        self.groups = Vec::new();
        self.found = Match::Nothing;
        self.run = None;
        self.matching.setting = Setting::default();
        self.matching.cameras.clear();
        self.replace = false;
        self.listed = Arc::default();
        self.phase = Phase::Finding;
        cx.notify();
        self.reading = Some(cx.spawn(async move |this, cx| {
            let found = off(move || files::find(&paths)).await;
            let (paths, missed) = found.unwrap_or_default();
            let mut reading = read(paths.clone());
            let known = this.update(cx, |this, cx| {
                this.missed = missed;
                this.phase = Phase::Reading {
                    read: 0,
                    of: paths.len(),
                };
                cx.notify();
            });
            if known.is_err() {
                return;
            }
            // They come back in whatever order they were read.
            let mut read: Vec<_> = paths.iter().map(|_| None).collect();
            let mut heard = 0;
            while let Some((index, taken)) = reading.next().await {
                read[index] = Some(taken);
                heard += 1;
                while let Ok((index, taken)) = reading.try_recv() {
                    read[index] = Some(taken);
                    heard += 1;
                }
                let of = paths.len();
                let told = this.update(cx, |this, cx| {
                    this.phase = Phase::Reading { read: heard, of };
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
            let shots = paths.into_iter().zip(read).map(|(path, taken)| Shot {
                name: name(&path),
                path,
                taken: taken.unwrap_or_else(|| Err("it could not be read".into())),
                picked: true,
                writing: Writing::No,
            });
            let shots = shots.collect();
            this.update(cx, |this, cx| this.opened(shots, cx)).ok();
        }));
    }

    /// The photos have been read.
    pub fn opened(&mut self, shots: Vec<Shot>, cx: &mut Context<Self>) {
        self.shots = shots;
        self.phase = Phase::Ready;
        self.look(cx);
    }

    pub fn is_open(&self) -> bool {
        !self.paths.is_empty()
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.is_writing() {
            return;
        }
        self.wanted.store(false, Ordering::Relaxed);
        (self.reading, self.looking) = (None, None);
        self.paths = Vec::new();
        self.shots = Vec::new();
        self.groups = Vec::new();
        self.found = Match::Nothing;
        self.run = None;
        self.phase = Phase::Ready;
        cx.notify();
    }

    pub fn is_writing(&self) -> bool {
        self.run.as_ref().is_some_and(|run| !run.over)
    }

    fn settled(&self, shot: &Shot) -> bool {
        shot.located() && !self.replace
    }

    /// Changes what photos are placed by, and places them again; those being
    /// written have their places, and the rest wait for the run to end.
    pub fn set(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        change(self);
        self.look(cx);
    }

    /// Says what a camera's clock was; None works it out again.
    pub fn set_camera(
        &mut self,
        camera: Option<String>,
        setting: Option<Setting>,
        cx: &mut Context<Self>,
    ) {
        self.set(cx, |this| {
            match setting.filter(|setting| *setting != Setting::default()) {
                Some(setting) => this.matching.cameras.insert(camera, setting),
                None => this.matching.cameras.remove(&camera),
            };
        });
    }

    /// Looks for the walks the photos were taken on. All of them are asked
    /// about, chosen or not, since each says something of its camera's clock.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        self.stale = self.is_writing();
        if self.stale {
            return;
        }
        self.wanted.store(false, Ordering::Relaxed);
        self.looking = None;
        cx.notify();
        if !matches!(self.phase, Phase::Ready) {
            return;
        }
        self.run = None;
        for shot in &mut self.shots {
            // What went wrong is still so, until it is tried again.
            if !matches!(shot.writing, Writing::Failed(_)) {
                shot.writing = Writing::No;
            }
        }
        let (mut asked, mut photos) = (Vec::new(), Vec::new());
        for (index, shot) in self.shots.iter().enumerate() {
            if let Ok(taken) = &shot.taken
                && let Some(wall) = taken.wall
            {
                asked.push(index);
                photos.push(Photo {
                    wall,
                    offset: taken.offset,
                    camera: taken.camera.clone(),
                    settled: self.settled(shot),
                });
            }
        }
        let by_files = self.by_files;
        let known = match by_files {
            true => !self.tracks.is_empty(),
            false => self.account.read(cx).is_on(),
        };
        if photos.is_empty() || !known {
            self.found = Match::Nothing;
            self.regroup();
            return;
        }
        let first = if by_files {
            "Reading the track files"
        } else {
            "Asking Strava for walks"
        };
        // What was found last stays on screen until there is something newer.
        if !matches!(self.found, Match::Found(_)) {
            self.found = Match::Looking(first.into());
            self.regroup();
        }
        let mut matching = self.matching.clone();
        if by_files {
            matching.tracks = self.tracks.clone();
        }
        let home = self.home(cx);
        matching.home = Some(home.clone());
        let wanted = Arc::new(AtomicBool::new(true));
        self.wanted = wanted.clone();
        let listed = self.listed.clone();
        let (tell, mut told) = mpsc::unbounded();
        let answer = off(move || {
            // Files wait for nobody.
            let _alone = (!by_files).then(|| STRAVA.lock());
            // Another change came while this one waited its turn.
            if !wanted.load(Ordering::Relaxed) {
                return None;
            }
            let matched = caught(BAD_WALKS, || {
                let mut doing = |doing: Doing| {
                    let _ = tell.unbounded_send(match doing {
                        Doing::Asking => first.to_owned(),
                        Doing::Reading(walk) => format!("Reading {}", walk.name),
                    });
                    match wanted.load(Ordering::Relaxed) {
                        true => ControlFlow::Continue(()),
                        false => ControlFlow::Break(()),
                    }
                };
                let matched = if by_files {
                    matching.place(&photos, &mut Listed::default(), &mut doing)
                } else {
                    let mut listed = listed.lock().unwrap_or_else(PoisonError::into_inner);
                    matching.place(&photos, &mut listed, &mut doing)
                };
                Ok(Found::new(matched?, asked, &photos, &home))
            });
            Some(matched)
        });
        self.looking = Some(cx.spawn(async move |this, cx| {
            while let Some(doing) = told.next().await {
                let heard = this.update(cx, |this, cx| {
                    if let Match::Looking(said) = &mut this.found {
                        *said = doing.into();
                        cx.notify();
                    }
                });
                if heard.is_err() {
                    return;
                }
            }
            let Some(answer) = answer.await.flatten() else {
                return;
            };
            this.update(cx, |this, cx| {
                this.found = match answer {
                    Ok(found) => Match::Found(Box::new(found)),
                    Err(error) if error.is::<NotConnected>() => Match::Nothing,
                    Err(error) => Match::Failed(format!("{error:#}").into()),
                };
                this.regroup();
                this.looking = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Asks Strava for its walks again: one may have reached it since.
    pub fn look_again(&mut self, cx: &mut Context<Self>) {
        self.listed = Arc::default();
        self.look(cx);
    }

    pub fn is_looking(&self) -> bool {
        self.looking.is_some()
    }

    pub fn matched(&self) -> Option<&Found> {
        match &self.found {
            Match::Found(found) => Some(found),
            _ => None,
        }
    }

    pub fn spot(&self, shot: usize) -> Option<&Spot> {
        self.matched()?.spots.get(&shot)
    }

    fn regroup(&mut self) {
        let mut groups: Vec<Group> = Vec::new();
        let unread: BTreeSet<_> = match self.matched() {
            Some(found) => {
                let unread = &found.matched.outcome.unread;
                unread.iter().map(|photo| found.asked[*photo]).collect()
            }
            None => BTreeSet::new(),
        };
        for (index, shot) in self.shots.iter().enumerate() {
            let kind = match &shot.taken {
                Err(_) => Kind::Damaged,
                Ok(taken) if taken.wall.is_none() => Kind::Undated,
                Ok(_) => match (self.matched(), self.spot(index)) {
                    (None, _) => Kind::All,
                    (_, Some(spot)) => Kind::Walk(spot.walk),
                    _ if unread.contains(&index) => Kind::Unread,
                    _ if self.settled(shot) => Kind::Tagged,
                    _ => Kind::Away,
                },
            };
            match groups.iter_mut().find(|group| group.kind == kind) {
                Some(group) => group.shots.push(index),
                None => groups.push(Group {
                    kind,
                    shots: vec![index],
                }),
            }
        }
        for group in &mut groups {
            // Two cameras' names say nothing of which photo came first.
            group.shots.sort_by_key(|shot| {
                let at = self.spot(*shot).and_then(|spot| spot.at);
                let taken = self.shots[*shot].taken.as_ref().ok();
                (at, taken.and_then(|taken| taken.wall), *shot)
            });
        }
        let matched = self.matched();
        groups.sort_by_key(|group| match group.kind {
            Kind::All => (0, 0),
            Kind::Walk(walk) => (1, matched.map_or(0, |found| found.walk(walk).start)),
            Kind::Unread => (2, 0),
            Kind::Away => (3, 0),
            Kind::Tagged => (4, 0),
            Kind::Undated => (5, 0),
            Kind::Damaged => (6, 0),
        });
        self.groups = groups;
    }

    /// Whether tagging would write this photo's place.
    pub fn is_ready(&self, index: usize) -> bool {
        let shot = &self.shots[index];
        let spot = self.spot(index);
        shot.picked
            && matches!(shot.writing, Writing::No | Writing::Failed(_))
            && !self.settled(shot)
            && spot.is_some_and(|spot| spot.place.is_some() && !spot.doubted)
    }

    pub fn tally(&self) -> Tally {
        let mut tally = Tally::default();
        for (index, shot) in self.shots.iter().enumerate() {
            let doubted = self.spot(index).is_some_and(|spot| spot.doubted);
            tally.picked += usize::from(shot.picked);
            tally.tagged += usize::from(shot.located());
            tally.ready += usize::from(self.is_ready(index));
            tally.doubted += usize::from(shot.picked && doubted);
        }
        tally
    }

    pub fn pick(&mut self, cx: &mut Context<Self>, picked: impl Fn(usize, &Shot) -> bool) {
        if self.is_writing() {
            return;
        }
        for (index, shot) in self.shots.iter_mut().enumerate() {
            shot.picked = picked(index, shot);
        }
        cx.notify();
    }

    /// The camera's clocks as they were read, or as they were said to be.
    pub fn readings(&self) -> &[Reading] {
        let found = self.matched();
        found.map_or(&[], |found| &found.matched.outcome.readings)
    }

    /// The photos of a reading, as positions in `shots`.
    pub fn shots_of<'a>(&'a self, reading: &'a Reading) -> impl Iterator<Item = usize> + 'a {
        let asked = self.matched().map_or(&[][..], |found| &found.asked);
        reading
            .photos
            .iter()
            .filter_map(|photo| asked.get(*photo).copied())
    }

    pub fn home(&self, cx: &App) -> TimeZone {
        cx.global::<Prefs>().home().unwrap_or_else(home)
    }

    /// Writes the places of the photos that are chosen and placed.
    pub fn tag(&mut self, cx: &mut Context<Self>) {
        if self.is_writing() || self.is_looking() {
            return;
        }
        let ready = (0..self.shots.len()).filter(|index| self.is_ready(*index));
        let work: Vec<_> = ready
            .filter_map(|index| {
                let place = self.spot(index)?.place?;
                Some((index, self.shots[index].path.clone(), place))
            })
            .collect();
        if work.is_empty() {
            return;
        }
        for (index, ..) in &work {
            self.shots[*index].writing = Writing::Waiting;
        }
        let wanted = Arc::new(AtomicBool::new(true));
        let (end, whole) = oneshot::channel();
        self.run = Some(Run {
            total: work.len(),
            done: 0,
            failed: 0,
            wanted: wanted.clone(),
            over: false,
            whole: Some(whole),
        });
        cx.notify();
        let (tell, mut told) = mpsc::unbounded();
        // Written whether or not anybody hears how it went.
        rayon::spawn(move || {
            work.into_par_iter().for_each(|(index, path, place)| {
                if !wanted.load(Ordering::Relaxed) {
                    let _ = tell.unbounded_send(Wrote::Skipped(index));
                    return;
                }
                let _ = tell.unbounded_send(Wrote::Begun(index));
                // Read again, so that what is shown is what is in the file.
                let done = caught(BAD_PHOTO, || {
                    files::write(&path, place)?;
                    files::read(&path)
                });
                let done = done.map_err(|error| format!("{error:#}").into());
                let _ = tell.unbounded_send(Wrote::Done(index, done));
            });
            let _ = end.send(());
        });
        self.writing = Some(cx.spawn(async move |this, cx| {
            while let Some(wrote) = told.next().await {
                let heard = this.update(cx, |this, cx| {
                    this.wrote(wrote);
                    while let Ok(wrote) = told.try_recv() {
                        this.wrote(wrote);
                    }
                    cx.notify();
                });
                if heard.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                if let Some(run) = &mut this.run {
                    run.over = true;
                }
                if this.leaving {
                    cx.quit();
                } else if this.stale {
                    this.look(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn wrote(&mut self, wrote: Wrote) {
        let Some(run) = &mut self.run else { return };
        match wrote {
            Wrote::Begun(index) => self.shots[index].writing = Writing::Now,
            Wrote::Skipped(index) => self.shots[index].writing = Writing::No,
            Wrote::Done(index, Ok(taken)) => {
                run.done += 1;
                self.shots[index].taken = Ok(taken);
                self.shots[index].writing = Writing::Done;
            }
            Wrote::Done(index, Err(error)) => {
                run.failed += 1;
                self.shots[index].writing = Writing::Failed(error);
            }
        }
    }

    /// Finishes the photos begun, and leaves the rest.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(run) = &self.run {
            run.wanted.store(false, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// Quits, once the photos begun are finished.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.is_writing() {
            return cx.quit();
        }
        self.leaving = true;
        self.stop(cx);
    }
}

impl Found {
    fn new(matched: Matched, asked: Vec<usize>, photos: &[Photo], home: &TimeZone) -> Self {
        let outcome = &matched.outcome;
        let doubted: BTreeSet<_> = outcome.doubts.iter().flat_map(|d| &d.photos).collect();
        let mut spots = BTreeMap::new();
        for placed in &outcome.placed {
            let spot = Spot {
                walk: placed.walk,
                place: Some(placed.place),
                at: Some(placed.at),
                doubted: doubted.contains(&placed.photo),
            };
            spots.insert(asked[placed.photo], spot);
        }
        for (walk, on) in &outcome.settled {
            for index in on {
                let photo = &photos[*index];
                let read = outcome.readings.iter();
                let read = read.clone().find(|reading| reading.camera == photo.camera);
                let walked = &matched.walks[*walk];
                let spot = Spot {
                    walk: *walk,
                    place: None,
                    at: match read {
                        Some(read) => instant(read, photo.wall, photo.offset, walked, home),
                        // Nothing of that camera's was to be placed, so nothing
                        // is said of its clock. This is only to put it in order.
                        None => Clock::Walk(0).instant(photo.wall, None, walked.offset, home),
                    },
                    doubted: false,
                };
                spots.insert(asked[*index], spot);
            }
        }
        Self {
            matched,
            spots,
            asked,
        }
    }

    pub fn walk(&self, index: usize) -> &Walk {
        &self.matched.walks[index]
    }
}

/// When a camera's clock, as it was read, showed `wall`.
pub fn instant(
    reading: &Reading,
    wall: DateTime,
    offset: Option<Offset>,
    walk: &Walk,
    home: &TimeZone,
) -> Option<i64> {
    let fast = SignedDuration::from_millis(reading.fast_ms);
    let wall = wall.checked_sub(fast).ok()?;
    reading.clock.instant(wall, offset, walk.offset, home)
}

/// Each clock worth offering, with how many of the camera's photos it puts on a
/// walk.
pub fn ways(reading: &Reading) -> Vec<(Clock, usize)> {
    let read = [(reading.clock.clone(), reading.fits)];
    read.into_iter().chain(reading.rivals.clone()).collect()
}

fn name(path: &std::path::Path) -> SharedString {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned().into()
}

/// Reads photos on every processor, stopping when nobody wants them any more.
fn read(paths: Vec<PathBuf>) -> mpsc::UnboundedReceiver<(usize, Result<Taken, SharedString>)> {
    let (tell, told) = mpsc::unbounded();
    rayon::spawn(move || {
        let _ = paths.par_iter().enumerate().try_for_each(|(index, path)| {
            let taken = caught(BAD_PHOTO, || files::read(path));
            let taken = taken.map_err(|error| format!("{error:#}").into());
            tell.unbounded_send((index, taken))
        });
    });
    told
}
