//! What the pages share: a line of text, how wide a window has to be for two
//! columns, and choosing files.

use std::path::PathBuf;

use koan_kit::{
    app::*,
    components::{Clear, Inset, Stack, Text, system_insets},
    // A page's width is compared with a length; the kit has no name for one.
    raw::px,
    theme::{Space, Tone, TypeRole},
};

/// Below this the options are a sheet over the photos rather than beside them.
const WIDE: Pixels = px(860.0);

pub fn wide(window: &Window) -> bool {
    window.viewport_size().width >= WIDE
}

/// Whether the app takes a phone's layout on a computer, to be looked at.
pub fn phone() -> bool {
    cfg!(target_os = "ios") || std::env::var_os("PHOTOWALKER_PHONE").is_some()
}

/// What the system draws over the window. A computer drawing a phone's layout
/// takes an iPhone's.
pub fn insets(window: &Window) -> Edges<Pixels> {
    if phone() && cfg!(not(target_os = "ios")) {
        return Edges {
            top: px(59.0),
            bottom: px(34.0),
            ..Edges::default()
        };
    }
    system_insets(Clear::System, window)
}

pub fn text(said: impl Into<SharedString>, role: TypeRole, tone: Tone) -> Text {
    Text::new(role).tone(tone).child(said.into())
}

/// A page's own column, which scrolls.
pub fn column() -> Stack {
    Stack::column().space(Space::Xl).page_margins().page_head()
}

/// A control under its name.
pub fn named(name: &'static str, control: impl IntoElement) -> Stack {
    Stack::column()
        .space(Space::Xs)
        .child(text(name, TypeRole::Meta, Tone::Muted))
        .child(control)
}

pub fn count(number: usize, what: &str) -> String {
    format!("{number} {what}{}", if number == 1 { "" } else { "s" })
}

#[derive(Clone, Copy, PartialEq)]
pub enum Choose {
    Folder,
    Files,
}

/// Asks for files or a folder, and says which. Nothing is said when the user
/// thinks better of it. A Linux desktop cannot ask for both at once.
pub fn choose(what: Choose, cx: &mut App, chosen: impl FnOnce(Vec<PathBuf>, &mut App) + 'static) {
    let asked = cx.prompt_for_paths(PathPromptOptions {
        files: what == Choose::Files,
        directories: what == Choose::Folder,
        multiple: true,
        prompt: None,
    });
    cx.spawn(async move |cx| {
        let paths = match asked.await {
            Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
            Ok(Err(error)) => return eprintln!("no file could be asked for: {error:#}"),
            _ => return,
        };
        cx.update(|cx| chosen(paths, cx));
    })
    .detach();
}
