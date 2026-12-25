//! What photos are placed by: which walks, what each camera's clock was set to,
//! and what is written over.

use std::collections::BTreeMap;

use jiff::civil::DateTime;
use koan_kit::{
    app::*,
    components::{
        Button, ButtonKind, ChoiceCards, FieldState, FieldWidth, FormSection, InputEvent, Picker,
        Segmented, Stack, TextField, Toggle, form_buttons, form_item, form_note, sheet,
    },
    // The strip's marks are placed by where they fall in time.
    raw::px,
    theme::{Icon, Look, Space, Tone, TypeRole},
};
use photowalker::walks::duration;
use photowalker_core::{
    clock::{Clock, length},
    matching::{Reading, Setting, Walk},
};

use crate::{
    account::Account,
    photos::add_tracks,
    roll::{Roll, instant, ways},
    strava::Connect,
    thumbs::Thumbs,
    ui::{count, named, text},
    zone::{Chosen, ZoneField},
};

type Camera = Option<String>;

/// How far from a recorded point a photo may be, in seconds.
const SLACKS: [(u32, &str); 6] = [
    (60, "1 minute"),
    (300, "5 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
    (3600, "1 hour"),
    (7200, "2 hours"),
];

/// The settings of a clock to choose from, in the picker's order. The last
/// asks for a zone.
const CLOCKS: [&str; 5] = [
    "work it out",
    "the zone the camera recorded",
    "the walk's local time",
    "home's time",
    "another time zone",
];

pub struct Options {
    roll: Entity<Roll>,
    connect: Entity<Connect>,
    cameras: BTreeMap<Camera, Fields>,
    _subscriptions: Vec<Subscription>,
}

/// A clock chosen from those offered.
enum Pick {
    /// None is to work it out.
    Clock(Option<Clock>),
    /// One in the zone the field for it has, and worked out while that is
    /// empty.
    Elsewhere,
}

/// The clock set to a zone, by its name or as an offset.
fn zoned(name: &str) -> Option<Clock> {
    Clock::parse(name).ok().flatten()
}

/// What is typed about one camera's clock.
struct Fields {
    zone: Entity<ZoneField>,
    /// The field for a zone shows, though none may have been given yet.
    elsewhere: bool,
    fast: Entity<FieldState>,
    refused: bool,
    _subscriptions: [Subscription; 2],
}

impl Options {
    pub fn new(
        roll: Entity<Roll>,
        account: Entity<Account>,
        thumbs: Entity<Thumbs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe_in(&roll, window, |this, _, window, cx| {
                this.follow(window, cx);
                cx.notify();
            }),
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
        ];
        Self {
            roll,
            connect: cx.new(|cx| Connect::new(account, cx)),
            cameras: BTreeMap::new(),
            _subscriptions: subscriptions,
        }
    }

    /// Another roll has been opened, and what was typed about the last one's
    /// cameras is not so of its own.
    pub fn opened(&mut self, cx: &mut Context<Self>) {
        self.cameras.clear();
        cx.notify();
    }

    /// Keeps fields for the cameras there are.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let roll = self.roll.read(cx);
        let cameras: Vec<_> = roll.readings().iter().map(|r| r.camera.clone()).collect();
        for camera in cameras {
            self.cameras
                .entry(camera)
                .or_insert_with_key(|camera| Fields::new(camera.clone(), window, cx));
        }
    }

    fn setting(&self, camera: &Camera, cx: &App) -> Setting {
        let matching = &self.roll.read(cx).matching;
        matching.cameras.get(camera).cloned().unwrap_or_default()
    }

    /// Takes one of the clocks offered. The field for a zone goes, or shows the
    /// one gone by.
    fn pick_clock(&mut self, camera: &Camera, pick: Pick, cx: &mut Context<Self>) {
        let elsewhere = matches!(pick, Pick::Elsewhere);
        let mut zone = None;
        if let Some(fields) = self.cameras.get_mut(camera) {
            fields.elsewhere = elsewhere;
            zone = zoned(fields.zone.read(cx).chosen());
        }
        let clock = match pick {
            Pick::Elsewhere => zone,
            Pick::Clock(clock) => clock,
        };
        cx.notify();
        self.set_clock(camera, clock, cx);
    }

    fn set_clock(&self, camera: &Camera, clock: Option<Clock>, cx: &mut Context<Self>) {
        let setting = Setting {
            clock,
            ..self.setting(camera, cx)
        };
        self.set(camera, setting, cx);
    }

    fn set(&self, camera: &Camera, setting: Setting, cx: &mut Context<Self>) {
        if setting != self.setting(camera, cx) {
            let camera = camera.clone();
            self.roll
                .update(cx, |roll, cx| roll.set_camera(camera, Some(setting), cx));
        }
    }

    fn walks(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let roll = self.roll.read(cx);
        let by_files = roll.by_files;
        let source = Segmented::new("source", ["Strava", "files"], usize::from(by_files))
            .named("where walks come from")
            .on_change(cx.listener(|this, chosen: &usize, _, cx| {
                let by_files = *chosen == 1;
                this.roll
                    .update(cx, |roll, cx| roll.set(cx, |roll| roll.by_files = by_files));
            }));
        let mut section = FormSection::titled("walks").row(source);
        if !by_files {
            return section.row(self.connect.clone());
        }
        for (index, file) in roll.tracks.iter().enumerate() {
            let name = file.file_name().unwrap_or(file.as_os_str());
            let name = name.to_string_lossy().into_owned();
            let remove = Button::new(("remove", index), ButtonKind::Text)
                .label("Remove")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.roll.update(cx, |roll, cx| {
                        roll.set(cx, |roll| drop(roll.tracks.remove(index)));
                    });
                }));
            section = section.row(form_item(name, None, vec![remove.into_any_element()], look));
        }
        let add = Button::new("add", ButtonKind::Bordered)
            .label("Add GPX, TCX or FIT files")
            .on_click(cx.listener(|this, _, _, cx| add_tracks(&this.roll, cx)));
        section.row(form_buttons(vec![add.into_any_element()], look))
    }

    fn camera(
        &self,
        index: usize,
        reading: &Reading,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let camera = reading.camera.clone();
        let name = camera.clone().unwrap_or("a camera without a name".into());
        let setting = self.setting(&camera, cx);
        let roll = self.roll.read(cx);
        let doubted = roll.matched().is_some_and(|found| {
            found
                .matched
                .outcome
                .doubts
                .iter()
                .any(|doubt| doubt.camera == camera)
        });
        let fields = self.cameras.get(&camera);
        let mut stack = Stack::column()
            .space(Space::M)
            .child(
                Stack::column()
                    .space(Space::Xxs)
                    .child(text(name, TypeRole::Body, Tone::Strong))
                    .child(text(
                        format!(
                            "{} of {} on a walk",
                            reading.fits,
                            count(reading.photos.len(), "photo")
                        ),
                        TypeRole::Meta,
                        Tone::Muted,
                    )),
            )
            .children(sample(roll, reading, look, cx));
        if doubted {
            let ways = ways(reading);
            let mut cards =
                ChoiceCards::new(("ways", index), None).named("what the clock was set to");
            for (way, fits) in &ways {
                let detail = match first(roll, reading, way, cx) {
                    Some(when) => format!("{}, the first at {when}", count(*fits, "photo")),
                    None => count(*fits, "photo"),
                };
                cards = cards.card(Icon::History, way.describe(), Some(detail));
            }
            let doubtful = camera.clone();
            stack = stack
                .child(form_note(
                    "more than one setting of this clock fits. choose what it was set to.",
                    Icon::Warning,
                    Tone::Warn,
                    look,
                ))
                .child(
                    cards.on_change(cx.listener(move |this, chosen: &usize, _, cx| {
                        if let Some((way, _)) = ways.get(*chosen) {
                            let way = Pick::Clock(Some(way.clone()));
                            this.pick_clock(&doubtful, way, cx);
                        }
                    })),
                );
        }
        let elsewhere = fields.is_some_and(|fields| fields.elsewhere);
        let chosen = match &setting.clock {
            _ if elsewhere => 4,
            None => 0,
            Some(Clock::Camera) => 1,
            Some(Clock::Walk(0)) => 2,
            Some(Clock::Home) => 3,
            Some(_) => 4,
        };
        let shown = match &setting.clock {
            // One of the ways offered above, which the picker has no name for.
            Some(clock @ (Clock::Walk(_) | Clock::Unchanged(_))) if chosen == 4 && !elsewhere => {
                clock.describe()
            }
            _ => CLOCKS[4].into(),
        };
        let mut names = CLOCKS.map(String::from);
        names[4] = shown;
        let picker = camera.clone();
        let picker = Picker::new(("clock", index), names, Some(chosen))
            .named("what the clock was set to")
            .on_change(cx.listener(move |this, chosen: &usize, _, cx| {
                let pick = match chosen {
                    1 => Pick::Clock(Some(Clock::Camera)),
                    2 => Pick::Clock(Some(Clock::Walk(0))),
                    3 => Pick::Clock(Some(Clock::Home)),
                    4 => Pick::Elsewhere,
                    _ => Pick::Clock(None),
                };
                this.pick_clock(&picker, pick, cx);
            }));
        stack = stack.child(named("the clock was set to", picker));
        if setting.clock.is_none() && reading.fits > 0 && !doubted {
            let read = format!("read as {}", reading.clock.describe());
            stack = stack.child(text(read, TypeRole::Fine, Tone::Muted));
        }
        if let Some(fields) = fields {
            stack = stack
                .when(elsewhere, |stack| stack.child(fields.zone.clone()))
                .child(named(
                    "and ran fast by",
                    TextField::new(&fields.fast)
                        .label("how fast the clock ran")
                        .width(FieldWidth::Fill)
                        .error(fields.refused),
                ))
                .when(fields.refused, |stack| {
                    let how =
                        "a length of time such as 1h or 2m30s, with a minus sign if it ran slow";
                    stack.child(text(how, TypeRole::Fine, Tone::Bad))
                });
        }
        stack.into_any_element()
    }
}

impl Fields {
    fn new(camera: Camera, window: &mut Window, cx: &mut Context<Options>) -> Self {
        let zone = cx.new(|cx| ZoneField::new("the clock's time zone", true, None, window, cx));
        let fast = cx.new(|cx| FieldState::new(window, cx).placeholder("0s"));
        let placed = camera.clone();
        let placed = cx.subscribe(&zone, move |this, _, Chosen(name), cx| {
            let clock = name.as_deref().and_then(zoned);
            this.set_clock(&placed, clock, cx);
        });
        let timed = cx.subscribe(&fast, move |this, fast, event, cx| {
            if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                return;
            }
            let typed = fast.read(cx).value().trim().to_owned();
            let read = match typed.as_str() {
                "" => Ok(0),
                typed => duration(typed).map(|fast| fast.as_millis() as i64),
            };
            if let Some(fields) = this.cameras.get_mut(&camera) {
                fields.refused = read.is_err();
            }
            cx.notify();
            if let Ok(fast_ms) = read {
                let setting = Setting {
                    fast_ms,
                    ..this.setting(&camera, cx)
                };
                this.set(&camera, setting, cx);
            }
        });
        Self {
            zone,
            elsewhere: false,
            fast,
            refused: false,
            _subscriptions: [placed, timed],
        }
    }
}

/// When a reading's first photo on a walk was taken, by another way to read the
/// clock.
fn first(roll: &Roll, reading: &Reading, way: &Clock, cx: &App) -> Option<String> {
    let found = roll.matched()?;
    let home = roll.home(cx);
    let mut read = reading.clone();
    read.clock = way.clone();
    let times = roll.shots_of(reading).filter_map(|shot| {
        let taken = roll.shots[shot].taken.as_ref().ok()?;
        found.matched.walks.iter().find_map(|walk| {
            let at = instant(&read, taken.wall?, taken.offset, walk, &home)?;
            (walk.start..=walk.end).contains(&at).then_some((at, walk))
        })
    });
    let (at, walk) = times.min_by_key(|(at, _)| *at)?;
    Some(walk.local(at, "%H:%M on %-d %b"))
}

/// A camera's photos in time, against the walk most of them are on or nearest:
/// what its clock showed, when that was, and a strip of the walk with a mark for
/// each photo.
fn sample(roll: &Roll, reading: &Reading, look: &Look, cx: &App) -> Option<AnyElement> {
    let found = roll.matched()?;
    let home = roll.home(cx);
    let walks = &found.matched.walks;
    let photos: Vec<(DateTime, _)> = roll
        .shots_of(reading)
        .filter_map(|shot| {
            let taken = roll.shots[shot].taken.as_ref().ok()?;
            Some((taken.wall?, taken.offset))
        })
        .collect();
    let times = |walk: &Walk| -> Vec<i64> {
        let at = |(wall, offset): &(DateTime, _)| instant(reading, *wall, *offset, walk, &home);
        photos.iter().filter_map(at).collect()
    };
    // The one with most of them, or else the one least far from any.
    let walk = walks.iter().max_by_key(|walk| {
        let times = times(walk);
        let on = times
            .iter()
            .filter(|at| (walk.start..=walk.end).contains(at))
            .count();
        let away = times
            .iter()
            .map(|at| (walk.start - at).max(at - walk.end).max(0))
            .min();
        (on, std::cmp::Reverse(away.unwrap_or(i64::MAX)))
    })?;
    let (wall, offset) = photos.iter().min_by_key(|(wall, offset)| {
        let at = instant(reading, *wall, *offset, walk, &home).unwrap_or(i64::MAX);
        (!(walk.start..=walk.end).contains(&at), *wall)
    })?;
    let taken = instant(reading, *wall, *offset, walk, &home)?;
    let face = |name: &'static str, time: String, date: String| {
        Stack::column()
            .space(Space::Xxs)
            .child(text(name, TypeRole::Fine, Tone::Muted))
            .child(text(time, TypeRole::Title, Tone::Strong))
            .child(text(date, TypeRole::Fine, Tone::Muted))
    };
    let faces = Stack::row()
        .space(Space::L)
        .child(face(
            "the camera showed",
            wall.strftime("%H:%M").to_string(),
            wall.strftime("%-d %b %Y").to_string(),
        ))
        .child(face(
            "on the walk it was",
            walk.local(taken, "%H:%M"),
            walk.local(taken, "%-d %b %Y"),
        ));
    // A quarter of the walk either side, so that photos off its ends show.
    let margin = ((walk.end - walk.start) / 4).max(15 * 60_000);
    let (from, to) = (walk.start - margin, walk.end + margin);
    let place = |at: i64| relative((at - from) as f32 / (to - from) as f32);
    let marks = times(walk)
        .into_iter()
        .filter(|at| (from..=to).contains(at))
        .map(|at| {
            let on = (walk.start..=walk.end).contains(&at);
            let tone = if on { Tone::Accent } else { Tone::Muted };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(place(at))
                .w(px(1.0))
                .bg(look.color(tone))
        });
    let strip = div()
        .relative()
        .w_full()
        .h(px(28.0))
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(place(walk.start))
                .w(relative(
                    (walk.end - walk.start) as f32 / (to - from) as f32,
                ))
                .bg(look.palette.surface.hsla()),
        )
        .children(marks);
    let ends = Stack::row()
        .justify_between()
        .child(text(
            walk.local(walk.start, "%H:%M"),
            TypeRole::Fine,
            Tone::Muted,
        ))
        .child(
            text(walk.name.clone(), TypeRole::Fine, Tone::Muted)
                .overflow_hidden()
                .text_ellipsis(),
        )
        .child(text(
            walk.local(walk.end, "%H:%M"),
            TypeRole::Fine,
            Tone::Muted,
        ));
    let stack = Stack::column()
        .space(Space::S)
        .child(faces)
        .child(strip)
        .child(ends)
        .when(reading.fast_ms != 0, |stack| {
            let way = if reading.fast_ms > 0 { "fast" } else { "slow" };
            let said = format!("the clock ran {} {way}", length(reading.fast_ms.abs()));
            stack.child(text(said, TypeRole::Fine, Tone::Muted))
        });
    Some(stack.into_any_element())
}

impl Render for Options {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let readings = self.roll.read(cx).readings().to_vec();
        let cameras: Vec<_> = readings
            .iter()
            .enumerate()
            .map(|(index, reading)| self.camera(index, reading, &look, cx))
            .collect();
        let roll = self.roll.read(cx);
        let slack = SLACKS
            .iter()
            .position(|(seconds, _)| *seconds == roll.matching.slack);
        let slack = Picker::new("slack", SLACKS.map(|(_, name)| name), slack)
            .named("how far from a recorded point a photo may be")
            .on_change(cx.listener(|this, chosen: &usize, _, cx| {
                let (seconds, _) = SLACKS[*chosen];
                this.roll.update(cx, |roll, cx| {
                    roll.set(cx, |roll| roll.matching.slack = seconds)
                });
            }));
        let replace = Toggle::new(
            "replace",
            "Replace places photos have already",
            roll.replace,
        )
        .on_change(cx.listener(|this, on: &bool, _, cx| {
            let on = *on;
            this.roll
                .update(cx, |roll, cx| roll.set(cx, |roll| roll.replace = on));
        }));
        Stack::column()
            .space(Space::L)
            .child(self.walks(&look, cx))
            .when(!cameras.is_empty(), |stack| {
                stack.child(FormSection::titled("camera clocks").rows(cameras))
            })
            .child(
                FormSection::titled("tagging")
                    .row(replace)
                    .row(named("how far from a recorded point a photo may be", slack)),
            )
    }
}

/// The options over the photos, where there is no room beside them.
pub struct OptionsSheet(Entity<Options>);

impl OptionsSheet {
    pub fn new(options: Entity<Options>) -> Self {
        Self(options)
    }
}

impl Render for OptionsSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let done = Button::new("done", ButtonKind::Text)
            .label("Done")
            .on_click(|_, _, cx| sheet::close(cx));
        let head = sheet::head("options", vec![done.into_any_element()], &look);
        let body = sheet::body("options", &look)
            .head(head)
            .child(self.0.clone());
        sheet::panel("options", &look).child(body)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use gpui::TestAppContext;

    use super::*;
    use crate::{prefs::Prefs, thumbs::thumbs};

    #[gpui::test]
    fn the_clock_that_is_shown_is_the_one_gone_by(cx: &mut TestAppContext) {
        cx.update(|cx| {
            koan_kit::theme::init(cx);
            cx.set_global(Prefs {
                home: Some("Europe/London".into()),
                ..Prefs::default()
            });
        });
        let (options, mut cx) = cx.add_window_view(|window, cx| {
            let account = cx.new(|_| Account::default());
            let roll = cx.new(|cx| Roll::new(account.clone(), cx));
            let thumbs = thumbs(cx);
            Options::new(roll, account, thumbs, window, cx)
        });
        let cx = &mut cx;
        let camera = Some("X-T5".to_owned());
        let zone = options.update_in(cx, |options, window, cx| {
            let fields = Fields::new(camera.clone(), window, cx);
            let zone = fields.zone.clone();
            options.cameras.insert(camera.clone(), fields);
            options.pick_clock(&camera, Pick::Elsewhere, cx);
            zone
        });
        zone.update_in(cx, |zone, window, cx| {
            zone.choose(Some("Africa/Cairo".into()), window, cx);
        });
        let cairo = zoned("Africa/Cairo");
        assert!(cairo.is_some());
        options.update(cx, |options, cx| {
            assert_eq!(options.setting(&camera, cx).clock, cairo);
            options.pick_clock(&camera, Pick::Clock(Some(Clock::Walk(0))), cx);
            assert_eq!(options.setting(&camera, cx).clock, Some(Clock::Walk(0)));
            assert!(!options.cameras[&camera].elsewhere);
            // The field still has Cairo in it, so that is what it means.
            options.pick_clock(&camera, Pick::Elsewhere, cx);
            assert_eq!(options.setting(&camera, cx).clock, cairo);
            options.opened(cx);
            assert!(options.cameras.is_empty());
        });
    }
}
