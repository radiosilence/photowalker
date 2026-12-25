//! The photowalker app, on macOS and Linux, and laid out for a phone too.
//!
//! What finds walks, places photos and writes files is the `photowalker`
//! library, which the command shares; here is what is shown and asked.

pub mod account;
pub mod maps;
pub mod options;
pub mod photos;
pub mod pictures;
pub mod prefs;
pub mod roll;
pub mod settings;
pub mod shell;
pub mod start;
pub mod strava;
pub mod thumbs;
pub mod ui;
pub mod update;
pub mod volumes;
pub mod welcome;
pub mod work;
pub mod zone;

use std::path::PathBuf;

use futures::{StreamExt, channel::mpsc};
use koan_kit::{
    app::*,
    components::{MainWindow, ToolbarMetrics},
    menu_bar::MenuBar,
    // The app starts before there is a window for the kit to be about.
    raw::{application, px, size},
    theme,
};

use crate::{
    prefs::Prefs,
    shell::{Page, Shell},
};

const ID: &str = "cc.blit.photowalker";

pub fn run() {
    // First: a process started to finish an update does that and ends here.
    let entered = koan_kit::update::enter(None);
    let application = application().with_assets(theme::icons::Assets);
    // Folders dropped on the Dock's icon come here, before the app is running
    // as often as after.
    let (tell, mut told) = mpsc::unbounded::<Vec<String>>();
    application.on_open_urls(move |urls| {
        let _ = tell.unbounded_send(urls);
    });
    application.run(move |cx| {
        theme::init(cx);
        cx.set_global(Prefs::load());
        cx.set_quit_mode(QuitMode::LastWindowClosed);
        MenuBar::new("photowalker")
            .version(update::VERSION)
            .updates()
            .settings()
            .install(cx);
        let opening = MainWindow::new("photowalker", ID)
            .size(1100.0, 780.0)
            .min(size(px(360.0), px(480.0)))
            .buttons_at(ToolbarMetrics::WINDOW_BUTTONS_ORIGIN)
            .open(cx, |window, cx| {
                let shell = cx.new(|cx| Shell::new(window, cx));
                let settings = shell.downgrade();
                cx.on_action(move |_: &koan_kit::menu_bar::Settings, cx| {
                    settings
                        .update(cx, |shell, cx| shell.show(Page::Settings, cx))
                        .ok();
                });
                let named = std::env::args_os().skip(1).map(PathBuf::from).collect();
                shell.update(cx, |shell, cx| shell.open(named, cx));
                let opened = shell.downgrade();
                cx.spawn(async move |cx| {
                    while let Some(urls) = told.next().await {
                        let files = urls.iter().filter_map(|url| file(url)).collect();
                        let open = opened.update(cx, |shell, cx| shell.open(files, cx));
                        if open.is_err() {
                            return;
                        }
                    }
                })
                .detach();
                shell
            });
        cx.spawn(async move |cx| match opening.await {
            Ok(window) => cx.update(|cx| {
                cx.set_global(update::MainWindow(window));
                update::init(entered, cx);
                cx.activate(true);
            }),
            Err(error) => {
                eprintln!("photowalker's window did not open: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}

/// The file a `file:` link names.
fn file(url: &str) -> Option<PathBuf> {
    reqwest::Url::parse(url).ok()?.to_file_path().ok()
}
