//! Connecting Strava, as the setup, the settings and the options show it.

use koan_kit::{
    app::*,
    components::{
        Button, ButtonKind, FieldState, FieldWidth, Stack, Status, TextField, form_buttons,
        form_note,
    },
    theme::{Icon, Look, Space, Tone, TypeRole, label},
};
use photowalker::credentials::App as OwnApp;

use crate::{
    account::{Account, State},
    ui::{named, text},
};

const APPS: &str = "https://www.strava.com/settings/api";

pub struct Connect {
    account: Entity<Account>,
    /// The fields for a Strava app of the user's own, once asked for.
    own: Option<(Entity<FieldState>, Entity<FieldState>)>,
    _account: Subscription,
}

impl Connect {
    pub fn new(account: Entity<Account>, cx: &mut Context<Self>) -> Self {
        let _account = cx.observe(&account, |this, account, cx| {
            if account.read(cx).is_on() {
                this.own = None;
            }
            cx.notify();
        });
        Self {
            account,
            own: None,
            _account,
        }
    }

    fn show_own(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = cx.new(|cx| FieldState::new(window, cx).number());
        let secret = cx.new(|cx| FieldState::new(window, cx).masked(true));
        id.update(cx, |field, cx| field.focus(window, cx));
        self.own = Some((id, secret));
        cx.notify();
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut own = None;
        if let Some((id, secret)) = &self.own {
            let value = |field: &Entity<FieldState>| field.read(cx).value().trim().to_owned();
            let app = OwnApp {
                client_id: value(id),
                client_secret: value(secret),
            };
            if app.client_id.is_empty() || app.client_secret.is_empty() {
                return;
            }
            own = Some(app);
            secret.update(cx, |field, cx| field.set_value("", window, cx));
        }
        self.account
            .update(cx, |account, cx| account.connect(own, cx));
    }
}

impl Render for Connect {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let account = self.account.read(cx);
        let problem = account.problem.clone();
        let mut stack = Stack::column().space(Space::M);
        match &account.state {
            State::Looking => {
                return stack.child(Status::new("Looking for a sign-in", Tone::Muted).busy(true));
            }
            State::Leaving => {
                return stack.child(Status::new("Disconnecting", Tone::Muted).busy(true));
            }
            State::On { name, own } => {
                let who = match name {
                    Some(name) => format!("{} {name}", label("Connected as")),
                    None => label("Connected").to_string(),
                };
                let leave = Button::new("disconnect", ButtonKind::Bordered)
                    .label("Disconnect")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.account
                            .update(cx, |account, cx| account.disconnect(cx));
                    }));
                return stack
                    .child(text(who, TypeRole::Body, Tone::Ink).icon(Icon::Success))
                    .when(*own, |stack| {
                        let how = "through a Strava app of your own";
                        stack.child(text(how, TypeRole::Meta, Tone::Muted))
                    })
                    .child(form_buttons(vec![leave.into_any_element()], &look));
            }
            State::Asking(page) => {
                let page = page.clone();
                let again = page.map(|page| {
                    Button::new("again", ButtonKind::Text)
                        .label("Open the page again")
                        .on_click(move |_, _, cx| cx.open_url(&page))
                        .into_any_element()
                });
                let cancel = Button::new("cancel", ButtonKind::Text)
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.account.update(cx, |account, cx| account.cancel(cx));
                    }));
                let buttons = again.into_iter().chain([cancel.into_any_element()]);
                return stack
                    .child(
                        Status::new("Waiting for Strava in your browser", Tone::Muted).busy(true),
                    )
                    .child(form_buttons(buttons.collect(), &look));
            }
            State::Off => {}
        }
        if let Some(problem) = problem {
            stack = stack.child(form_note(problem, Icon::Warning, Tone::Bad, &look));
        }
        if let Some((id, secret)) = &self.own {
            let apps = Button::new("apps", ButtonKind::Link)
                .label("Your app's page on Strava")
                .on_click(|_, _, cx| cx.open_url(APPS));
            stack = stack
                .child(named(
                    "client ID",
                    TextField::new(id)
                        .label("client ID")
                        .width(FieldWidth::Name),
                ))
                .child(named(
                    "client secret",
                    TextField::new(secret)
                        .label("client secret")
                        .width(FieldWidth::Fill),
                ))
                .child(div().flex().child(apps));
        }
        // Strava asks that the button is worded so.
        let connect = Button::new("connect", ButtonKind::Prominent)
            .text("Connect with Strava")
            .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx)));
        let mut buttons = vec![connect.into_any_element()];
        buttons.push(match self.own {
            Some(_) => Button::new("shared", ButtonKind::Text)
                .label("Use photowalker's app")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.own = None;
                    cx.notify();
                }))
                .into_any_element(),
            None => Button::new("own", ButtonKind::Text)
                .label("Use a Strava app of your own")
                .on_click(cx.listener(|this, _, window, cx| this.show_own(window, cx)))
                .into_any_element(),
        });
        stack.child(form_buttons(buttons, &look))
    }
}
