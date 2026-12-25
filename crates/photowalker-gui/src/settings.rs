//! What the setup asks, the updates, and what this is.

use koan_kit::{
    app::*,
    components::{Button, ButtonKind, FormRow, FormSection, PageHeader, ScrollArea, form_buttons},
    theme::{Look, Measure},
};

use crate::{
    account::Account,
    strava::Connect,
    ui::column,
    update,
    welcome::{HOME, MAPS, home_field, maps_toggle},
    zone::ZoneField,
};

pub struct Settings {
    connect: Entity<Connect>,
    zone: Entity<ZoneField>,
    _subscriptions: Vec<Subscription>,
}

impl Settings {
    pub fn new(account: Entity<Account>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let connect = cx.new(|cx| Connect::new(account, cx));
        let (zone, kept) = home_field(window, cx);
        let mut subscriptions = vec![kept];
        let fetched = koan_kit::update::fetch(cx);
        subscriptions.extend(fetched.map(|fetch| cx.observe(&fetch, |_, _, cx| cx.notify())));
        Self {
            connect,
            zone,
            _subscriptions: subscriptions,
        }
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let source = Button::new("source", ButtonKind::Link)
            .label("Source and licences")
            .on_click(|_, _, cx| cx.open_url(env!("CARGO_PKG_REPOSITORY")));
        let content = column()
            .measure(Measure::Page)
            .child(PageHeader::new("Settings"))
            .child(FormSection::titled("Strava").row(self.connect.clone()))
            .child(
                FormSection::titled("Maps")
                    .row(maps_toggle(cx))
                    .footer(MAPS),
            )
            .child(
                FormSection::titled("Home's time zone")
                    .row(self.zone.clone())
                    .footer(HOME),
            )
            .children(update::section(&look, cx))
            .child(
                FormSection::titled("About")
                    .row(FormRow::new("version").value(update::VERSION))
                    .row(form_buttons(vec![source.into_any_element()], &look)),
            );
        div().size_full().flex().flex_col().child(
            ScrollArea::new("settings", content)
                .shrinks()
                .gives()
                .under_bar(),
        )
    }
}
