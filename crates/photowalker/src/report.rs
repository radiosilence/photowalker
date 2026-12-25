//! How `tag` shows its work: links and colours on the way out, and what is
//! under way while it waits. Output that does not go to a terminal has none of
//! it: anstream takes out the first two, and indicatif does not draw the last.

use std::{path::Path, time::Duration};

use anstyle::{AnsiColor, RgbColor, Style};
use indicatif::{ProgressBar, ProgressFinish, ProgressStyle};
use photowalker_core::track::Place;
use url::Url;

// The terminal's own palette, so that they suit its theme.
pub const STRONG: Style = Style::new().bold();
pub const WALK: Style = AnsiColor::Magenta.on_default().bold();
pub const PHOTO: Style = AnsiColor::Cyan.on_default();
pub const PLACED: Style = AnsiColor::Green.on_default();
pub const KEPT: Style = AnsiColor::Blue.on_default();
/// The orange Strava asks for on a link to it.
pub const STRAVA: Style = RgbColor(0xfc, 0x52, 0x00).on_default().underline();
pub const QUIET: Style = Style::new().dimmed();
pub const PLACE: Style = AnsiColor::Green.on_default().underline();
pub const DOUBT: Style = AnsiColor::Yellow.on_default();
pub const WRONG: Style = AnsiColor::Red.on_default();

/// Says what is under way until it is dropped.
pub fn working(what: &'static str) -> ProgressBar {
    let bar = ProgressBar::new_spinner()
        .with_message(what)
        .with_finish(ProgressFinish::AndClear);
    bar.enable_steady_tick(Duration::from_millis(100));
    bar
}

/// The same, with how many of `many` are done.
pub fn counting(what: &'static str, many: usize) -> ProgressBar {
    let style = ProgressStyle::with_template("{spinner:.cyan} {msg}: {pos:.green} of {len}");
    let bar = working(what).with_style(style.expect("a template that parses"));
    bar.set_length(many as u64);
    bar
}

/// Text that opens an address, in a terminal that knows how. Others show the
/// text alone.
pub fn link(text: &str, address: &str) -> String {
    format!("\x1b]8;;{address}\x1b\\{text}\x1b]8;;\x1b\\")
}

/// A place to five decimals, about a metre, that opens on a map.
pub fn place(
    Place {
        latitude,
        longitude,
        ..
    }: Place,
) -> String {
    let text = format!("{latitude:.5}, {longitude:.5}");
    let map = format!(
        "https://www.openstreetmap.org/?mlat={latitude:.6}&mlon={longitude:.6}#map=18/{latitude:.6}/{longitude:.6}"
    );
    format!("{PLACE}{}{PLACE:#}", link(&text, &map))
}

/// A photo's name, padded to `width`, that opens the photo.
pub fn photo(name: &str, path: &Path, width: usize) -> String {
    let padding = " ".repeat(width.saturating_sub(name.chars().count()));
    let file = std::path::absolute(path).ok();
    match file.and_then(|file| Url::from_file_path(file).ok()) {
        Some(file) => format!("{PHOTO}{}{PHOTO:#}{padding}", link(name, file.as_str())),
        None => format!("{PHOTO}{name}{PHOTO:#}{padding}"),
    }
}

/// Without what a terminal would obey. File names and the names of walks can
/// hold anything.
pub fn plain(text: &str) -> String {
    text.replace(char::is_control, " ")
}
