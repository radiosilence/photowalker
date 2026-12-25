//! photowalker on koan-kit's updater, which keeps the Mac app and the AppImage
//! up to date from the GitHub releases.

use koan_kit::{
    app::*,
    theme::Look,
    update::{self, Cask, Channel, Entered, Product, Updater},
};
use photowalker::credentials;

use crate::{
    prefs::{self, Prefs},
    shell::Shell,
};

/// A build from main is given one of its own.
pub const VERSION: &str = match option_env!("PHOTOWALKER_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
const BUILD: &str = match option_env!("PHOTOWALKER_BUILD") {
    Some(commit) => commit,
    None => "source",
};

/// The window that is open, for the updater and for quitting to ask in.
pub struct MainWindow {
    pub window: AnyWindowHandle,
    pub shell: WeakEntity<Shell>,
}

impl Global for MainWindow {}

pub fn init(entered: Entered, cx: &mut App) {
    let app = Updater {
        product: Product {
            name: "photowalker",
            repo: "radiosilence/photowalker",
            version: VERSION,
            dmg: "Photowalker.dmg",
            appimage: "photowalker-gui",
            cask: Some(Cask {
                token: "photowalker",
                upgrade: "brew upgrade --cask radiosilence/tap/photowalker",
            }),
        },
        build: BUILD,
        entered,
        helper: None,
        cache: prefs::cache(),
        state: credentials::directory().unwrap_or_else(|_| prefs::cache()),
        // None while photos are written, which is no time to offer a restart:
        // the update is installed when the app next quits.
        window: |cx| {
            let main = cx.try_global::<MainWindow>()?;
            let shell = main.shell.upgrade()?;
            let writing = shell.read(cx).roll.read(cx).is_writing();
            (!writing).then_some(main.window)
        },
        notice: |said, _| eprintln!("{said}"),
    };
    update::init(app, cx);
    update::follow(cx.global::<Prefs>().updating(), cx);
}

/// None for a build from source, which never updates.
pub fn section(look: &Look, cx: &App) -> Option<AnyElement> {
    let change = |cx: &mut App, change: &dyn Fn(&mut Prefs)| {
        Prefs::change(cx, change);
        update::follow(cx.global::<Prefs>().updating(), cx);
    };
    update::section(
        cx.global::<Prefs>().updating(),
        move |on, cx| change(cx, &|prefs| prefs.updates = on),
        move |channel, cx| change(cx, &|prefs| prefs.main = Some(channel == Channel::Main)),
        look,
        cx,
    )
}
