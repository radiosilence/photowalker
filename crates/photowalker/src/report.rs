//! How `tag` shows its work: links and colours on the way out, and what is
//! under way while it waits. Output that does not go to a terminal has none of
//! it: anstream takes out the first two, and indicatif does not draw the last.

use std::{path::Path, time::Duration};

use anstyle::{AnsiColor, Style};
use indicatif::{ProgressBar, ProgressFinish, ProgressStyle};
use photowalker_core::track::Place;
use url::Url;

pub const STRONG: Style = Style::new().bold();
pub const QUIET: Style = Style::new().dimmed();
pub const LINK: Style = Style::new().underline();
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
    let style = ProgressStyle::with_template("{spinner} {msg}: {pos} of {len}");
    working(what)
        .with_style(style.expect("a template that parses"))
        .with_position(0)
        .with_length(many as u64)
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
    format!("{LINK}{}{LINK:#}", link(&text, &map))
}

/// A photo's name, padded to `width`, that opens the photo.
pub fn photo(name: &str, path: &Path, width: usize) -> String {
    let padding = " ".repeat(width.saturating_sub(name.chars().count()));
    let file = std::path::absolute(path).ok();
    match file.and_then(|file| Url::from_file_path(file).ok()) {
        Some(file) => link(name, file.as_str()) + &padding,
        None => name.to_owned() + &padding,
    }
}

/// Without what a terminal would obey. File names and the names of walks can
/// hold anything.
pub fn plain(text: &str) -> String {
    text.replace(char::is_control, " ")
}
