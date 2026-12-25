//! The setup: where walks come from, whether maps are fetched, and home's time
//! zone. Every step can be skipped, and Settings has them all.

use koan_kit::{
    app::*,
    components::{Button, ButtonKind, Inset, ScrollArea, Stack, Steps, Toggle, title_text},
    theme::{Look, Measure, Space, Tone, TypeRole},
};
use photowalker::walks::home;

use crate::{
    account::Account,
    prefs::Prefs,
    strava::Connect,
    ui::text,
    zone::{Chosen, ZoneField},
};

const STEPS: [&str; 3] = ["walks", "maps", "home"];

pub struct Welcome {
    step: usize,
    account: Entity<Account>,
    connect: Entity<Connect>,
    zone: Entity<ZoneField>,
    _subscriptions: [Subscription; 3],
}

pub struct Finished;

impl EventEmitter<Finished> for Welcome {}

/// A field for home's time zone, which keeps what is chosen, and shows what was
/// chosen in the other: the setup and the settings have one each.
pub fn home_field<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
) -> (Entity<ZoneField>, [Subscription; 2]) {
    let known = |cx: &App| {
        let said = cx.global::<Prefs>().home.clone();
        said.or_else(|| Some(home().iana_name()?.to_owned()))
    };
    let first = known(cx);
    let field = cx.new(|cx| ZoneField::new("home's time zone", false, first, window, cx));
    let shown = field.clone();
    let moved = cx.observe_global_in::<Prefs>(window, move |_, window, cx| {
        let known = known(cx).unwrap_or_default();
        shown.update(cx, |field, cx| field.show(known, window, cx));
    });
    let kept = cx.subscribe(&field, |_, _, Chosen(zone), cx| {
        Prefs::change(cx, |prefs| prefs.home = zone.clone());
    });
    (field, [kept, moved])
}

pub fn maps_toggle(cx: &App) -> Toggle {
    Toggle::new("maps", "Show maps", cx.global::<Prefs>().maps)
        .on_change(|on, _, cx| Prefs::change(cx, |prefs| prefs.maps = *on))
}

pub const MAPS: &str = "Maps come from OpenStreetMap, which can tell from the pieces asked for roughly where your photos were taken. Without them a photo shows only that it has a place, with links to maps elsewhere.";

pub const HOME: &str = "Used when a camera's clock was left at home's time on a walk abroad.";

impl Welcome {
    pub fn new(account: Entity<Account>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let connect = cx.new(|cx| Connect::new(account.clone(), cx));
        let (zone, [kept, moved]) = home_field(window, cx);
        let observed = cx.observe(&account, |_, _, cx| cx.notify());
        Self {
            step: 0,
            account,
            connect,
            zone,
            _subscriptions: [kept, moved, observed],
        }
    }

    pub fn go(&mut self, step: usize, cx: &mut Context<Self>) {
        self.step = step.min(STEPS.len() - 1);
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.account.update(cx, |account, cx| account.cancel(cx));
        Prefs::change(cx, |prefs| prefs.welcomed = true);
        cx.emit(Finished);
    }
}

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let (title, about, control) = match self.step {
            0 => (
                "Where your walks are",
                "photowalker puts photos where you were when you took them, by the walks you recorded. Connect Strava and it finds them there; or skip this, and choose GPX, TCX or FIT files instead.",
                self.connect.clone().into_any_element(),
            ),
            1 => ("Maps", MAPS, maps_toggle(cx).into_any_element()),
            _ => (
                "Home's time zone",
                HOME,
                self.zone.clone().into_any_element(),
            ),
        };
        let last = self.step + 1 == STEPS.len();
        let back = Button::new("back", ButtonKind::Text)
            .label("Back")
            .on_click(cx.listener(|this, _, _, cx| this.go(this.step - 1, cx)));
        let skip = Button::new("skip", ButtonKind::Text)
            .label("Skip setup")
            .on_click(cx.listener(|this, _, _, cx| this.finish(cx)));
        // On the first step the way forward is to connect, until that is done.
        let kind = if self.step == 0 && !self.account.read(cx).is_on() {
            ButtonKind::Bordered
        } else {
            ButtonKind::Prominent
        };
        let next = Button::new("next", kind)
            .label(match self.step {
                0 if !self.account.read(cx).is_on() => "Without Strava",
                _ if last => "Done",
                _ => "Continue",
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if last {
                    this.finish(cx);
                } else {
                    this.go(this.step + 1, cx);
                }
            }));
        let content = Stack::column()
            .measure(Measure::Prose)
            .space(Space::Xl)
            .page_margins()
            .page_head()
            .child(Steps::new("steps", STEPS, self.step))
            .child(
                Stack::column()
                    .space(Space::M)
                    .child(title_text(koan_kit::theme::label(title), &look))
                    .child(text(about, TypeRole::Body, Tone::Muted)),
            )
            .child(control)
            .child(
                Stack::row()
                    .space(Space::M)
                    .items_center()
                    .when(self.step > 0, |row| row.child(back))
                    .when(!last, |row| row.child(skip))
                    .child(div().flex_1())
                    .child(next),
            );
        div().size_full().flex().flex_col().child(
            ScrollArea::new("welcome", content)
                .shrinks()
                .gives()
                .under_bar(),
        )
    }
}
