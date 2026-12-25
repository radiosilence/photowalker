//! The photos that are open, under the walks they were taken on: which are
//! chosen, where each goes, and tagging them.

use std::{cell::Cell, ops::Range, path::Path, rc::Rc};

use koan_kit::{
    app::*,
    components::{
        Button, ButtonKind, Inset, Inspector, KoanContextMenu, Menu, MenuEntry, PageHeader,
        ProgressBar, ProgressRow, RowKind, RowList, RowListState, RowMetrics, ScrollArea, Stack,
        TileArt, TileGrid, TileMark, TileSleeve, bar_inset, form_buttons, form_note, sheet,
        width_probe,
    },
    // A tile's map is placed by the point over its corner; the kit's tile has
    // no slot there.
    raw::px,
    theme::{Icon, Look, Space, Tone, TypeRole},
};
use photowalker::strava::{ACTIVITY, Activity};
use photowalker_core::{matching::Walk, track::Place};

use crate::{
    account::Account,
    maps::{self, Maps},
    options::{Options, OptionsSheet},
    pictures::{Picture, Pictures},
    prefs::Prefs,
    roll::{Group, Kind, Match, Phase, Roll, Writing},
    thumbs::Thumbs,
    ui::{Choose, choose, count, insets, text, wide},
};

/// The side of the map on a tile, and of the pin alone.
const MAP: f32 = 60.0;
const PIN: f32 = 22.0;

/// Failures listed; the tiles say the rest.
const LISTED: usize = 5;

pub struct Photos {
    roll: Entity<Roll>,
    account: Entity<Account>,
    thumbs: Entity<Thumbs>,
    maps: Entity<Maps>,
    options: Entity<Options>,
    list: RowListState,
    rows: Rc<Vec<Row>>,
    /// What `rows` were made from.
    laid: (usize, Vec<Group>),
    width: Rc<Cell<Option<Pixels>>>,
    /// Whether the options stand beside the photos.
    beside: bool,
    /// The photo last chosen or not, where a range begins.
    last: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone)]
enum Row {
    Heading(usize),
    /// Some of a group's photos, by their places in it.
    Tiles(usize, Range<usize>),
}

impl Photos {
    pub fn new(
        roll: Entity<Roll>,
        account: Entity<Account>,
        thumbs: Entity<Thumbs>,
        maps: Entity<Maps>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let options =
            cx.new(|cx| Options::new(roll.clone(), account.clone(), thumbs.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&roll, |_, _, cx| cx.notify()),
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.observe(&maps, |_, _, cx| cx.notify()),
        ];
        let list = RowListState::new();
        list.set_lead(true, 0, RowKind::Heading);
        Self {
            roll,
            account,
            thumbs,
            maps,
            options,
            list,
            rows: Rc::default(),
            laid: (0, Vec::new()),
            width: Rc::default(),
            beside: false,
            last: None,
            _subscriptions: subscriptions,
        }
    }

    /// Another roll has been opened.
    pub fn opened(&mut self, cx: &mut Context<Self>) {
        self.last = None;
        self.list.scroll_to_top();
        self.thumbs.update(cx, |thumbs, cx| thumbs.clear(cx));
        self.options.update(cx, |options, cx| options.opened(cx));
        cx.notify();
    }

    pub fn show_options(&self, window: &mut Window, cx: &mut App) {
        let options = self.options.clone();
        let view = cx.new(|_| OptionsSheet::new(options));
        sheet::present(view, window, cx);
    }

    fn lay(&mut self, columns: usize, cx: &App) {
        let groups = &self.roll.read(cx).groups;
        if self.laid.0 == columns && self.laid.1 == *groups {
            return;
        }
        let mut rows = Vec::new();
        for (index, group) in groups.iter().enumerate() {
            if group.kind != Kind::All {
                rows.push(Row::Heading(index));
            }
            let count = group.shots.len();
            let starts = (0..count).step_by(columns);
            rows.extend(starts.map(|at| Row::Tiles(index, at..(at + columns).min(count))));
        }
        self.list.reset(rows.len(), RowKind::Heading);
        self.rows = Rc::new(rows);
        self.laid = (columns, groups.clone());
    }

    /// Chooses a photo or no longer does; with Shift, all from the last one to
    /// it, as they stand on the page.
    fn click(&mut self, index: usize, range: bool, cx: &mut Context<Self>) {
        let last = self.last.replace(index);
        self.roll.update(cx, |roll, cx| {
            let Some(shot) = roll.shots.get(index) else {
                return;
            };
            let picked = !shot.picked;
            let order: Vec<_> = roll
                .groups
                .iter()
                .flat_map(|g| g.shots.iter().copied())
                .collect();
            let place = |wanted: usize| order.iter().position(|shot| *shot == wanted);
            let chosen = match (last.filter(|_| range).and_then(place), place(index)) {
                (Some(from), Some(to)) => order[from.min(to)..=from.max(to)].to_vec(),
                _ => vec![index],
            };
            roll.pick(cx, |shot, was| {
                if chosen.contains(&shot) {
                    picked
                } else {
                    was.picked
                }
            });
        });
    }

    /// The title, what is under way and what is in the way.
    fn lead(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let roll = self.roll.read(cx);
        let tally = roll.tally();
        let total = roll.shots.len();
        let mut stack = Stack::column().space(Space::L).page_margins().page_head();
        let mut header = PageHeader::data(roll.title.clone());
        if matches!(roll.phase, Phase::Ready) {
            let mut said = count(total, "photo");
            if tally.tagged > 0 {
                said += &format!(", {} tagged", tally.tagged);
            }
            header = header.detail(text(said, TypeRole::Control, Tone::Muted));
        }
        stack = stack.child(header);
        match roll.phase {
            Phase::Finding => {
                return stack
                    .child(ProgressRow::new("finding", "looking for photos").flush(true))
                    .into_any_element();
            }
            Phase::Reading { read, of } => {
                let row = ProgressRow::new("reading", "reading photos")
                    .flush(true)
                    .counts(format!("{read} of {of}"))
                    .fraction(Some(read as f32 / of.max(1) as f32));
                return stack.child(row).into_any_element();
            }
            Phase::Ready => {}
        }
        if !roll.missed.is_empty() {
            let missed = roll.missed.join("\n");
            stack = stack.child(form_note(missed, Icon::Warning, Tone::Warn, look));
        }
        if total == 0 {
            let none = "no photos here that can be given a place";
            return stack
                .child(text(none, TypeRole::Body, Tone::Muted))
                .into_any_element();
        }
        let pick = |id: &'static str, name: &'static str, which: fn(&crate::roll::Shot) -> bool| {
            Button::new(id, ButtonKind::Text)
                .label(name)
                .disabled(roll.is_writing())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.last = None;
                    this.roll
                        .update(cx, |roll, cx| roll.pick(cx, |_, shot| which(shot)));
                }))
        };
        stack = stack.child(
            Stack::wrapping()
                .space(Space::M)
                .items_center()
                .child(text("select", TypeRole::Control, Tone::Muted))
                .child(pick("all", "all", |_| true))
                .child(pick("none", "none", |_| false))
                .child(pick("untagged", "untagged", |shot| !shot.located())),
        );
        let options = |id: &'static str, name: &'static str| {
            Button::new(id, ButtonKind::Bordered)
                .label(name)
                .on_click(cx.listener(|this, _, window, cx| this.show_options(window, cx)))
                .into_any_element()
        };
        match &roll.found {
            Match::Nothing if roll.by_files => {
                let ask = Button::new("tracks", ButtonKind::Bordered)
                    .label("Choose track files")
                    .on_click(cx.listener(|this, _, _, cx| add_tracks(&this.roll, cx)));
                stack = stack
                    .child(text(
                        "there are no track files to place photos by",
                        TypeRole::Body,
                        Tone::Ink,
                    ))
                    .when(!self.beside, |stack| {
                        stack.child(form_buttons(vec![ask.into_any_element()], look))
                    });
            }
            Match::Nothing if !self.account.read(cx).is_on() => {
                let connect = Button::new("strava", ButtonKind::Bordered)
                    .text("Connect with Strava")
                    .busy(matches!(
                        self.account.read(cx).state,
                        crate::account::State::Asking(_)
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.account
                            .update(cx, |account, cx| account.connect(None, cx));
                    }));
                let tracks = Button::new("tracks", ButtonKind::Bordered)
                    .label("Choose track files")
                    .on_click(cx.listener(|this, _, _, cx| add_tracks(&this.roll, cx)));
                let problem = self.account.read(cx).problem.clone();
                stack = stack
                    .child(text(
                        "there are no walks to place photos by",
                        TypeRole::Body,
                        Tone::Ink,
                    ))
                    .when_some(problem, |stack, problem| {
                        stack.child(form_note(problem, Icon::Warning, Tone::Bad, look))
                    })
                    .when(!self.beside, |stack| {
                        let ways = vec![connect.into_any_element(), tracks.into_any_element()];
                        stack.child(form_buttons(ways, look))
                    });
            }
            Match::Nothing => {}
            Match::Looking(said) => {
                stack = stack.child(ProgressRow::new("looking", said.clone()).flush(true));
            }
            Match::Failed(error) => {
                let again = Button::new("again", ButtonKind::Bordered)
                    .label("Try again")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.roll.update(cx, |roll, cx| roll.look_again(cx));
                    }));
                stack = stack
                    .child(form_note(error.clone(), Icon::Warning, Tone::Bad, look))
                    .child(form_buttons(vec![again.into_any_element()], look));
            }
            Match::Found(found) => {
                let outcome = &found.matched.outcome;
                let unplaced = outcome.placed.is_empty() && tally.tagged < total;
                if unplaced && roll.run.is_none() {
                    stack = stack.child(form_note(
                        outcome.found.clone(),
                        Icon::Info,
                        Tone::Muted,
                        look,
                    ));
                    if !self.beside {
                        stack = stack.child(form_buttons(
                            vec![options("clock", "Clock and walks")],
                            look,
                        ));
                    }
                }
                for doubt in &outcome.doubts {
                    let camera = doubt.camera.as_deref().unwrap_or("a camera without a name");
                    let said = format!(
                        "the clock of {camera} can be read in {} ways, which put its photos in different places. {} waiting until you say which it was.",
                        doubt.ways.len(),
                        match doubt.photos.len() {
                            1 => "1 photo is".into(),
                            several => format!("{several} photos are"),
                        }
                    );
                    stack = stack.child(form_note(said, Icon::Warning, Tone::Warn, look));
                }
                if !outcome.doubts.is_empty() && !self.beside {
                    stack = stack.child(form_buttons(vec![options("doubts", "Say which")], look));
                }
            }
        }
        let failed = roll.shots.iter().filter_map(|shot| match &shot.writing {
            Writing::Failed(error) => Some(format!("{}: {error}", shot.name)),
            _ => None,
        });
        let failed: Vec<_> = failed.collect();
        if !failed.is_empty() {
            let more = failed.len().saturating_sub(LISTED);
            let mut said = failed[..failed.len() - more].join("\n");
            if more > 0 {
                said += &format!("\nand {more} more");
            }
            stack = stack.child(form_note(said, Icon::Warning, Tone::Bad, look));
        }
        // Photos that are not grouped have no heading to keep them off this.
        let bare = matches!(roll.groups.first(), Some(group) if group.kind == Kind::All);
        stack
            .when(bare, |stack| stack.inset_bottom(Space::L))
            .into_any_element()
    }

    /// How many are chosen, and tagging them.
    fn foot(&self, look: &Look, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let roll = self.roll.read(cx);
        let tally = roll.tally();
        let mut bar = Stack::row()
            .space(Space::M)
            .items_center()
            .page_margins()
            .inset_y(Space::M);
        let mut line = None;
        match &roll.run {
            Some(run) if !run.over => {
                let gone = run.done + run.failed;
                line = Some(
                    ProgressBar::new("run", Some(gone as f32 / run.total.max(1) as f32)).thin(),
                );
                let said = format!("{gone} of {}", run.total);
                bar = bar
                    .child(text(said, TypeRole::Meta, Tone::Ink))
                    .child(div().flex_1())
                    .child(
                        Button::new("stop", ButtonKind::Bordered)
                            .label("Stop")
                            .busy(run.stopping())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.roll.update(cx, |roll, cx| roll.stop(cx));
                            })),
                    );
            }
            run => {
                let mut said = Vec::new();
                if let Some(run) = run {
                    said.push(format!("{} tagged", count(run.done, "photo")));
                    if run.failed > 0 {
                        said.push(format!("{} failed", run.failed));
                    }
                } else {
                    said.push(format!("{} selected", tally.picked));
                }
                if tally.doubted > 0 {
                    said.push(format!("{} with a clock in doubt", tally.doubted));
                }
                let credit = cx.global::<Prefs>().maps && tally.tagged + tally.ready > 0;
                let tag = Button::new("tag", ButtonKind::Prominent)
                    .label(match tally.ready {
                        0 => "Tag photos".into(),
                        ready => format!("Tag {}", count(ready, "photo")),
                    })
                    .disabled(tally.ready == 0 || roll.is_looking())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.roll.update(cx, |roll, cx| roll.tag(cx));
                    }));
                bar = bar
                    .child(
                        Stack::column()
                            .flex_1()
                            .min_w_0()
                            .child(text(said.join(", "), TypeRole::Meta, Tone::Ink))
                            .when(credit, |column| {
                                column.child(
                                    div()
                                        .id("credit")
                                        .cursor_pointer()
                                        .on_click(|_, _, cx| cx.open_url(maps::CREDIT_PAGE))
                                        .child(text(maps::CREDIT, TypeRole::Fine, Tone::Muted)),
                                )
                            }),
                    )
                    .child(tag);
            }
        }
        div()
            .relative()
            .flex_shrink_0()
            .bg(look.palette.bg.hsla())
            .border_t(look.hairline)
            .border_color(look.palette.rule.hsla())
            .pb(insets(window).bottom)
            .children(line.map(|line| div().absolute().top_0().left_0().right_0().child(line)))
            .child(bar)
            .into_any_element()
    }
}

/// Asks for track files, and goes by them.
pub fn add_tracks(roll: &Entity<Roll>, cx: &mut App) {
    let roll = roll.downgrade();
    choose(Choose::Files, cx, move |files, cx| {
        roll.update(cx, |roll, cx| {
            roll.set(cx, |roll| {
                roll.by_files = true;
                roll.tracks.extend(files);
                roll.tracks.sort();
                roll.tracks.dedup();
            });
        })
        .ok();
    });
}

impl Render for Photos {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        self.thumbs.update(cx, |thumbs, _| thumbs.frame());
        self.maps.update(cx, |maps, _| maps.frame());
        let beside = wide(window);
        self.beside = beside;
        let panel = RowMetrics::inspector(&look) + look.spaced(40.0);
        let guess = window.viewport_size().width - if beside { panel } else { px(0.0) };
        let grid = TileGrid::for_look(self.width.get().unwrap_or(guess), &look);
        self.lay(grid.columns, cx);
        let lead = Rc::new(Cell::new(Some(self.lead(&look, cx))));
        let tiles = Tiles {
            roll: self.roll.clone(),
            thumbs: self.thumbs.clone(),
            maps: self.maps.clone(),
            page: cx.entity().downgrade(),
        };
        let rows = self.rows.clone();
        self.list.at_text_scale(look.scale.text);
        // It changes height as the photos are read and walks are found.
        let page = cx.entity().downgrade();
        let list = RowList::new(&self.list, move |index, window, cx| match rows.get(index) {
            Some(Row::Heading(group)) => tiles.heading(*group, window, cx),
            Some(Row::Tiles(group, range)) => tiles.row(*group, range.clone(), grid, window, cx),
            None => div().into_any_element(),
        })
        .lead(move |window, cx| {
            // Drawn more than once a frame only when the list is measured
            // again, and then it is made anew.
            lead.take().unwrap_or_else(|| {
                let look = Look::of(window, cx);
                let made = page.update(cx, |page, cx| page.lead(&look, cx));
                made.unwrap_or_else(|_| div().into_any_element())
            })
        })
        .under_bar()
        .clear_of_foot()
        .named("photos");
        let photos = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(list)
            .child(width_probe(self.width.clone(), cx.entity().entity_id()));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(photos)
                    .when(beside, |row| {
                        let options = Stack::column()
                            .inset_all(Space::L)
                            .child(self.options.clone());
                        let body = ScrollArea::new("options", options);
                        row.child(
                            div()
                                .w(panel)
                                .h_full()
                                .flex_shrink_0()
                                .pt(bar_inset(window, cx))
                                .child(Inspector::new("options").body(body)),
                        )
                    }),
            )
            .child(self.foot(&look, window, cx))
    }
}

/// What a row of the list is made with.
#[derive(Clone)]
struct Tiles {
    roll: Entity<Roll>,
    thumbs: Entity<Thumbs>,
    maps: Entity<Maps>,
    page: WeakEntity<Photos>,
}

/// `Hike`, or `TrailRun` as people write it.
fn sport(name: &str) -> String {
    let mut words = String::new();
    for letter in name.chars() {
        if letter.is_uppercase() && !words.is_empty() {
            words.push(' ');
        }
        words.extend(letter.to_lowercase());
    }
    words
}

/// What is said of a walk under its name.
fn about(walk: &Walk, activity: Option<&Activity>, photos: usize) -> String {
    let sport = activity
        .and_then(|activity| activity.sport.as_deref())
        .map(sport);
    let far = activity.and_then(|activity| activity.metres);
    let far = far.map(|metres| format!("{:.1} km", metres / 1000.0));
    let parts = [sport, far, Some(walk.when()), Some(count(photos, "photo"))];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

impl Tiles {
    fn heading(&self, group: usize, _: &mut Window, cx: &mut App) -> AnyElement {
        let roll = self.roll.read(cx);
        let Some(shown) = roll.groups.get(group) else {
            return div().into_any_element();
        };
        let shots = shown.shots.clone();
        let photos = shots.len();
        let picked = shots.iter().all(|shot| roll.shots[*shot].picked);
        let mut link = None;
        let (title, detail): (SharedString, String) = match (shown.kind, roll.matched()) {
            (Kind::Walk(index), Some(found)) => {
                let walk = found.walk(index);
                let activity = found.matched.activities.get(index);
                link = activity.map(|activity| format!("{ACTIVITY}{}", activity.id));
                (walk.name.clone().into(), about(walk, activity, photos))
            }
            (Kind::Unread, _) => ("the walk could not be read".into(), count(photos, "photo")),
            (Kind::Tagged, _) => ("tagged already".into(), count(photos, "photo")),
            (Kind::Undated, _) => ("without a capture time".into(), count(photos, "photo")),
            (Kind::Damaged, _) => ("could not be read".into(), count(photos, "photo")),
            _ => ("on no recorded walk".into(), count(photos, "photo")),
        };
        let choose = self.roll.clone();
        let select = Button::new(("group", group), ButtonKind::Text)
            .label(if picked { "Deselect" } else { "Select" })
            .disabled(roll.is_writing())
            .on_click(move |_, _, cx| {
                let shots = shots.clone();
                choose.update(cx, |roll, cx| {
                    roll.pick(cx, |index, was| match shots.contains(&index) {
                        true => !picked,
                        false => was.picked,
                    });
                });
            });
        // A watch may have synced since, or a walk been put right.
        let missing = matches!(shown.kind, Kind::Away | Kind::Unread) && !roll.by_files;
        let again = missing.then(|| {
            let roll = self.roll.clone();
            Button::new(("again", group), ButtonKind::Text)
                .label("Ask Strava again")
                .disabled(self.roll.read(cx).is_writing() || self.roll.read(cx).is_looking())
                .on_click(move |_, _, cx| roll.update(cx, |roll, cx| roll.look_again(cx)))
        });
        Stack::row()
            .w_full()
            .space(Space::M)
            .page_margins()
            .inset_top(Space::Xl)
            .inset_bottom(Space::M)
            .items_start()
            .child(
                Stack::column()
                    .space(Space::Xs)
                    .flex_1()
                    .min_w_0()
                    .child(text(title, TypeRole::TitleSmall, Tone::Strong))
                    .child(text(detail, TypeRole::Meta, Tone::Muted))
                    .children(link.map(|link| {
                        // Strava asks that the link is worded so.
                        let link = Button::new(("view", group), ButtonKind::Link)
                            .text("View on Strava")
                            .on_click(move |_, _, cx| cx.open_url(&link));
                        div().flex().child(link)
                    })),
            )
            .children(again)
            .child(select)
            .into_any_element()
    }

    fn row(
        &self,
        group: usize,
        range: Range<usize>,
        grid: TileGrid,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let groups = &self.roll.read(cx).groups;
        let shots = groups.get(group).and_then(|group| group.shots.get(range));
        let shots = shots.unwrap_or_default().to_vec();
        let mut row = div()
            .flex()
            .flex_row()
            .items_start()
            .gap(grid.gap)
            .px(grid.inset)
            .h(grid.row);
        for shot in shots {
            row = row.child(self.tile(shot, grid.side, window, cx));
        }
        row.into_any_element()
    }

    fn tile(&self, index: usize, side: Pixels, window: &mut Window, cx: &mut App) -> AnyElement {
        let look = Look::of(window, cx);
        let roll = self.roll.read(cx);
        let Some(shot) = roll.shots.get(index) else {
            return div().into_any_element();
        };
        let (path, name, picked) = (shot.path.clone(), shot.name.clone(), shot.picked);
        let writing = matches!(shot.writing, Writing::Now | Writing::Waiting);
        let fraction = match shot.writing {
            Writing::Waiting => Some(0.0),
            Writing::Now => Some(0.5),
            _ => None,
        };
        let (status, tone) = status(roll, index);
        // A place that is only a guess is not shown as though it were known.
        let spot = roll.spot(index).filter(|spot| !spot.doubted);
        let known = shot.taken.as_ref().ok().and_then(|taken| taken.place);
        let place = match shot.writing {
            Writing::Done => known,
            _ => spot.and_then(|spot| spot.place).or(known),
        };
        let sleeve = match Pictures::get(&self.thumbs, &path, cx) {
            Picture::Here(image) => TileSleeve::Image {
                image,
                arrival: None,
                ground: None,
            },
            Picture::Coming => TileSleeve::Loading,
            Picture::None => TileSleeve::Missing,
        };
        let art = TileArt::new(("photo", index), side, sleeve)
            .pick(Some(picked))
            .mark((writing && fraction == Some(0.5)).then_some(TileMark::Starting))
            .on_device(fraction);
        let map = place.map(|place| self.pin(index, place, &look, window, cx));
        let spoken = format!("{name}, {status}");
        let page = self.page.clone();
        div()
            .id(("tile", index))
            .role(a11y::Role::CheckBox)
            .aria_label(spoken)
            .aria_selected(picked)
            .flex()
            .flex_col()
            .w(side)
            .gap(TileGrid::caption_gap())
            .cursor_pointer()
            .on_click(move |event, _, cx| {
                let range = event.modifiers().shift;
                page.update(cx, |page, cx| page.click(index, range, cx))
                    .ok();
            })
            .child(div().relative().child(art).children(map))
            .child(line(name, TypeRole::Meta, Tone::Ink))
            .child(line(status, TypeRole::Fine, tone))
            .koan_context_menu(("menu", index), window, cx, move |menu, _, _| {
                links(menu, place, &path)
            })
            .into_any_element()
    }

    /// Where a photo is, in the corner of its tile. A press says where else to
    /// see it.
    fn pin(
        &self,
        index: usize,
        place: Place,
        look: &Look,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let side = if cx.global::<Prefs>().maps { MAP } else { PIN };
        let path = self.roll.read(cx).shots[index].path.clone();
        div()
            .id(("map", index))
            .absolute()
            .right(px(6.0))
            .bottom(px(6.0))
            // A press is on the map, and not on the photo under it.
            .occlude()
            .cursor_pointer()
            .border(look.hairline)
            .border_color(look.palette.bg.hsla())
            .child(maps::small(&self.maps, place, side, look, cx))
            .koan_menu_on_press(("places", index), window, cx, move |menu, _, _| {
                links(menu, Some(place), &path)
            })
            .into_any_element()
    }
}

fn line(said: impl Into<SharedString>, role: TypeRole, tone: Tone) -> impl IntoElement {
    text(said, role, tone)
        .w_full()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
}

fn links(mut menu: Menu, place: Option<Place>, path: &Path) -> Menu {
    if let Some(place) = place {
        menu = menu.label(format!("{:.5}, {:.5}", place.latitude, place.longitude));
        for (name, link) in maps::elsewhere(place) {
            let open = MenuEntry::data(format!("Open in {name}")).icon(Icon::OpenExternal);
            menu = menu.item(open.on_click(move |_, _, cx| cx.open_url(&link)));
        }
        menu = menu.separator();
    }
    let path = path.to_path_buf();
    let folder = if cfg!(target_os = "macos") {
        "Show in Finder"
    } else {
        "Show in its folder"
    };
    let show = MenuEntry::data(folder).icon(Icon::Folder);
    menu.item(show.on_click(move |_, _, cx| cx.reveal_path(&path)))
}

/// What a tile says under its photo's name.
fn status(roll: &Roll, index: usize) -> (SharedString, Tone) {
    let shot = &roll.shots[index];
    match &shot.writing {
        Writing::Waiting => return ("waiting".into(), Tone::Muted),
        Writing::Now => return ("tagging".into(), Tone::Accent),
        Writing::Done => return ("tagged".into(), Tone::Ok),
        Writing::Failed(error) => return (error.clone(), Tone::Bad),
        Writing::No => {}
    }
    let taken = match &shot.taken {
        Ok(taken) => taken,
        Err(error) => return (error.clone(), Tone::Bad),
    };
    let spot = roll.spot(index);
    if taken.located && !roll.replace {
        return ("tagged".into(), Tone::Ok);
    }
    if let (Some(spot), Some(found)) = (spot, roll.matched())
        && let Some(at) = spot.at
    {
        let time = found.walk(spot.walk).local(at, "%H:%M:%S");
        return match spot.doubted {
            true => (format!("{time}?").into(), Tone::Warn),
            false => (time.into(), Tone::Muted),
        };
    }
    match taken.wall {
        Some(wall) => (
            wall.strftime("%-d %b %Y %H:%M").to_string().into(),
            Tone::Muted,
        ),
        None => ("no capture time".into(), Tone::Muted),
    }
}

#[cfg(test)]
mod tests {
    use jiff::tz::Offset;

    use super::*;

    #[test]
    fn a_walk_is_said_as_people_write_it() {
        let walk = Walk {
            name: "Up the hill".into(),
            start: 1_781_424_720_000,
            end: 1_781_447_940_000,
            offset: Offset::constant(1),
        };
        let activity = Activity {
            id: 1,
            metres: Some(12_345.0),
            sport: Some("TrailRun".into()),
        };
        assert_eq!(
            about(&walk, Some(&activity), 2),
            format!("trail run, 12.3 km, {}, 2 photos", walk.when())
        );
        assert_eq!(about(&walk, None, 1), format!("{}, 1 photo", walk.when()));
    }
}
