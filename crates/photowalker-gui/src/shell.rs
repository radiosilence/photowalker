//! The window: the page that shows, the bar over it, and what is asked over
//! both.

use std::path::PathBuf;

use koan_kit::{
    app::*,
    components::{
        BlurHeader, Toolbar, ToolbarButton, moves_window, page_shown,
        sheet::{self, Confirm, Layer},
    },
    theme::{Icon, Look, follow_appearance},
};

use crate::{
    account::Account,
    maps,
    photos::Photos,
    prefs::Prefs,
    roll::Roll,
    settings::Settings,
    start::{Open, Start},
    thumbs,
    ui::{count, insets, phone, wide},
    welcome::{Finished, Welcome},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Welcome,
    Start,
    Photos,
    Settings,
}

pub struct Shell {
    page: Page,
    /// Where Settings was opened from.
    behind: Page,
    pub roll: Entity<Roll>,
    pub account: Entity<Account>,
    pub welcome: Entity<Welcome>,
    pub photos: Entity<Photos>,
    start: Entity<Start>,
    settings: Entity<Settings>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let account = cx.new(Account::new);
        let roll = cx.new(|cx| Roll::new(account.clone(), cx));
        let (thumbs, maps) = (thumbs::thumbs(cx), maps::maps(cx));
        let photos =
            cx.new(|cx| Photos::new(roll.clone(), account.clone(), thumbs, maps, window, cx));
        let welcome = cx.new(|cx| Welcome::new(account.clone(), window, cx));
        let start = cx.new(Start::new);
        let settings = cx.new(|cx| Settings::new(account.clone(), window, cx));
        let asking = sheet::asking(cx);
        let subscriptions = vec![
            follow_appearance(window, cx),
            cx.observe(&asking, |_, _, cx| cx.notify()),
            cx.observe(&roll, |_, _, cx| cx.notify()),
            cx.subscribe(&welcome, |this, _, _: &Finished, cx| {
                this.show(Page::Start, cx)
            }),
            cx.subscribe(&start, |this, _, Open(paths), cx| {
                this.open(paths.clone(), cx)
            }),
        ];
        let page = match cx.global::<Prefs>().welcomed {
            true => Page::Start,
            false => Page::Welcome,
        };
        Self {
            page,
            behind: Page::Start,
            roll,
            account,
            welcome,
            photos,
            start,
            settings,
            _subscriptions: subscriptions,
        }
    }

    pub fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        // It can restart the app, and changes what photos are placed by.
        if page == Page::Settings && self.roll.read(cx).is_writing() {
            return;
        }
        if page == Page::Settings && self.page != Page::Settings {
            self.behind = self.page;
        }
        self.page = page;
        cx.notify();
    }

    /// Opens photos and folders, unless some are being written.
    pub fn open(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.roll.read(cx).is_writing() {
            return;
        }
        if let [folder] = paths.as_slice()
            && folder.is_dir()
        {
            let folder = folder.clone();
            Prefs::change(cx, |prefs| prefs.opened(folder));
        }
        self.roll.update(cx, |roll, cx| roll.open(paths, cx));
        self.photos.update(cx, |photos, cx| photos.opened(cx));
        self.show(Page::Photos, cx);
    }

    /// Whether the app may close now. While photos are written it asks, and if
    /// that is meant, goes once those begun are finished.
    pub fn may_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let roll = self.roll.read(cx);
        let Some(run) = roll.run.as_ref().filter(|run| !run.over) else {
            return true;
        };
        let left = run.total - run.done - run.failed;
        let ask = Confirm {
            title: "stop tagging?".into(),
            verb: "stop and quit".into(),
            destructive: false,
            lines: vec![format!("{} not tagged yet.", count(left, "photo")).into()],
            note: Some("Those begun are finished first.".into()),
        };
        let roll = self.roll.clone();
        sheet::confirm(ask, window, cx, move |cx| {
            roll.update(cx, |roll, cx| roll.leave(cx));
        });
        false
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let page = match self.page {
            Page::Settings => self.behind,
            _ => {
                self.roll.update(cx, |roll, cx| roll.close(cx));
                Page::Start
            }
        };
        self.show(page, cx);
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let page: AnyView = match self.page {
            Page::Welcome => self.welcome.clone().into(),
            Page::Start => self.start.clone().into(),
            Page::Photos => self.photos.clone().into(),
            Page::Settings => self.settings.clone().into(),
        };
        page_shown(self.page as u8, window, cx);
        let writing = self.roll.read(cx).is_writing();
        let mut bar = Toolbar::new().under_window_buttons(!phone());
        if matches!(self.page, Page::Photos | Page::Settings) {
            bar = bar.leading(
                ToolbarButton::new("back", Icon::Back, "Back")
                    .help("back")
                    .disabled(self.page == Page::Photos && writing)
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            );
        }
        bar = bar.principal(moves_window(div().id("title").size_full(), window, cx));
        if self.page == Page::Photos && !wide(window) {
            let photos = self.photos.clone();
            bar = bar.trailing(
                ToolbarButton::new("options", Icon::Tuning, "Options")
                    .help("options")
                    .on_click(move |_, window, cx| {
                        photos.update(cx, |photos, cx| photos.show_options(window, cx));
                    }),
            );
        }
        if matches!(self.page, Page::Start | Page::Photos) {
            bar = bar.trailing(
                ToolbarButton::new("settings", Icon::Settings, "Settings")
                    .help("settings")
                    .disabled(writing)
                    .on_click(cx.listener(|this, _, _, cx| this.show(Page::Settings, cx))),
            );
        }
        let insets = insets(window);
        let header = BlurHeader::new("header").toolbar(bar).clear_of(Edges {
            top: insets.top,
            ..Edges::default()
        });
        div()
            .id("shell")
            .relative()
            .size_full()
            .bg(look.palette.bg.hsla())
            .pl(insets.left)
            .pr(insets.right)
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                if this.page != Page::Welcome {
                    this.open(dropped.paths().to_vec(), cx);
                }
            }))
            .child(page)
            .child(header)
            .children(sheet::presented(window, cx).map(|s| sheet::layered(Layer::Sheet, s)))
            .children(sheet::overlay(window, cx).map(|q| sheet::layered(Layer::Question, q)))
    }
}
