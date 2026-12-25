//! A field that takes a time zone, by name or as an offset, and offers those
//! that match what is typed.

use std::sync::OnceLock;

use jiff::{Timestamp, tz::TimeZone};
use koan_kit::{
    app::*,
    components::{FieldState, FieldWidth, InputEvent, Stack, SuggestionRow, TextField},
    theme::{Space, Tone, TypeRole},
};
use photowalker_core::clock;

use crate::ui::text;

const OFFERED: usize = 6;

pub struct ZoneField {
    field: Entity<FieldState>,
    /// Whether an offset such as +02:00 will do.
    offsets: bool,
    name: &'static str,
    chosen: SharedString,
    refused: bool,
    _field: Subscription,
}

/// What was chosen: a zone's name, an offset, or nothing at all.
pub struct Chosen(pub Option<String>);

impl EventEmitter<Chosen> for ZoneField {}

impl ZoneField {
    pub fn new(
        name: &'static str,
        offsets: bool,
        chosen: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chosen = SharedString::from(chosen.unwrap_or_default());
        let field = cx.new(|cx| {
            let field = FieldState::new(window, cx).default_value(chosen.clone());
            field.placeholder(if offsets {
                "Africa/Cairo or +02:00"
            } else {
                "Europe/London"
            })
        });
        let _field = cx.subscribe_in(&field, window, |this, _, event, window, cx| match event {
            InputEvent::Change => {
                this.refused = false;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                let typed = this.typed(cx);
                let known = this.known(&typed) || typed.is_empty();
                // What is offered first is what was most likely meant.
                let first = offered(&typed).first().map(|name| (*name).to_owned());
                let choice = if known { Some(typed) } else { first };
                this.choose(choice, window, cx);
            }
            InputEvent::Blur => {
                let typed = this.typed(cx);
                if this.known(&typed) || typed.is_empty() {
                    this.choose(Some(typed), window, cx);
                }
            }
            InputEvent::Focus => {}
        });
        Self {
            field,
            offsets,
            name,
            chosen,
            refused: false,
            _field,
        }
    }

    pub fn chosen(&self) -> &str {
        &self.chosen
    }

    /// Shows what was chosen somewhere else.
    pub fn show(&mut self, chosen: String, window: &mut Window, cx: &mut Context<Self>) {
        if *self.chosen == *chosen {
            return;
        }
        self.refused = false;
        self.chosen = chosen.into();
        let value = self.chosen.clone();
        self.field
            .update(cx, |field, cx| field.set_value(value, window, cx));
        cx.notify();
    }

    fn typed(&self, cx: &App) -> String {
        self.field.read(cx).value().trim().to_owned()
    }

    fn known(&self, name: &str) -> bool {
        self.offsets && clock::offset(name).is_some()
            || !name.is_empty() && TimeZone::get(name).is_ok()
    }

    pub(crate) fn choose(
        &mut self,
        choice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some(choice) = choice else {
            self.refused = true;
            return;
        };
        self.refused = false;
        if *self.chosen == *choice {
            return;
        }
        self.show(choice.clone(), window, cx);
        cx.emit(Chosen((!choice.is_empty()).then_some(choice)));
    }
}

impl Render for ZoneField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.typed(cx);
        let settled = *self.chosen == *typed || self.offsets && clock::offset(&typed).is_some();
        let offered = if settled { Vec::new() } else { offered(&typed) };
        let field = TextField::new(&self.field)
            .label(self.name)
            .width(FieldWidth::Fill)
            .error(self.refused);
        Stack::column()
            .space(Space::Xs)
            .child(field)
            .when(self.refused, |stack| {
                stack.child(text(
                    "no time zone is called that",
                    TypeRole::Fine,
                    Tone::Bad,
                ))
            })
            .children(offered.into_iter().map(|name| {
                SuggestionRow::new(name, name)
                    .figure(ahead(name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose(Some(name.to_owned()), window, cx);
                    }))
            }))
    }
}

fn names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let names = jiff::tz::db().available().map(|name| name.to_string());
        // The rest are old names for these, and ones like `Etc/GMT+5`.
        let mut names: Vec<_> = names
            .filter(|name| name.contains('/') && !name.starts_with("Etc/") || name == "UTC")
            .collect();
        names.sort();
        names
    })
}

/// The zones whose name has what was typed in it, those with a part that
/// begins with it first.
fn offered(typed: &str) -> Vec<&'static str> {
    let wanted = typed.to_lowercase().replace(' ', "_");
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<_> = names()
        .iter()
        .filter_map(|name| {
            let lower = name.to_lowercase();
            let begins = lower.split('/').any(|part| part.starts_with(&wanted));
            lower.contains(&wanted).then_some((!begins, name.as_str()))
        })
        .collect();
    found.sort();
    found
        .into_iter()
        .map(|(_, name)| name)
        .take(OFFERED)
        .collect()
}

/// How far ahead of UTC a zone is today.
fn ahead(name: &str) -> String {
    let zone = TimeZone::get(name).unwrap_or(TimeZone::UTC);
    format!("UTC{}", zone.to_offset(Timestamp::now()))
}

#[cfg(test)]
mod tests {
    use super::offered;

    #[test]
    fn a_zone_is_found_by_its_city_or_its_continent() {
        assert_eq!(offered("cairo"), ["Africa/Cairo"]);
        assert_eq!(offered("new york"), ["America/New_York"]);
        assert_eq!(offered("lond").first(), Some(&"Europe/London"));
        assert!(offered("africa/").len() > 1);
        assert!(offered("").is_empty() && offered("nowhere at all").is_empty());
    }
}
