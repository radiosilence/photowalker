//! The first page: which photos to work on, from a card, a disk, a folder or
//! the photos themselves.

use std::path::{Path, PathBuf};

use koan_kit::{
    app::*,
    components::{Button, ButtonKind, FormSection, ListRow, PageHeader, ScrollArea, form_buttons},
    theme::Look,
};

use crate::{
    prefs::Prefs,
    ui::{Choose, choose, column},
    volumes::{Volumes, title},
};

pub struct Start {
    volumes: Entity<Volumes>,
    _volumes: Subscription,
}

/// Photos and folders to open.
pub struct Open(pub Vec<PathBuf>);

impl EventEmitter<Open> for Start {}

impl Start {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let volumes = cx.new(Volumes::new);
        let _volumes = cx.observe(&volumes, |_, _, cx| cx.notify());
        Self { volumes, _volumes }
    }

    fn ask(&self, what: Choose, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        choose(what, cx, move |paths, cx| {
            this.update(cx, |_, cx| cx.emit(Open(paths))).ok();
        });
    }
}

/// A folder as people write it, from their home folder.
fn homely(path: &Path) -> String {
    let home = std::env::home_dir();
    match home.and_then(|home| Some(path.strip_prefix(home).ok()?.to_owned())) {
        Some(rest) if rest == Path::new("") => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

impl Render for Start {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(window, cx);
        let folder = Button::new("folder", ButtonKind::Prominent)
            .label("Choose a folder")
            .on_click(cx.listener(|this, _, _, cx| this.ask(Choose::Folder, cx)));
        let files = Button::new("files", ButtonKind::Bordered)
            .label("Choose photos")
            .on_click(cx.listener(|this, _, _, cx| this.ask(Choose::Files, cx)));
        let row = |id: String,
                   name: SharedString,
                   detail: String,
                   path: PathBuf,
                   cx: &mut Context<Self>| {
            ListRow::new(SharedString::from(id))
                .title(name)
                .detail(detail)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Open(vec![path.clone()]))))
                .into_any_element()
        };
        let found = self.volumes.read(cx).found.clone();
        let disks: Vec<_> = found
            .into_iter()
            .map(|volume| {
                // A card's other folders are the camera's own business.
                let path = match volume.camera {
                    true => volume.path.join("DCIM"),
                    false => volume.path.clone(),
                };
                let detail = if volume.camera { "camera card" } else { "disk" };
                let id = format!("disk {}", volume.path.display());
                row(id, volume.name, detail.into(), path, cx)
            })
            .collect();
        let recent = cx.global::<Prefs>().recent.clone();
        let recent: Vec<_> = recent
            .into_iter()
            .map(|path| {
                let id = format!("recent {}", path.display());
                row(id, title(&path).into(), homely(&path), path, cx)
            })
            .collect();
        let content = column()
            .child(PageHeader::new("Tag photos"))
            .child(form_buttons(
                vec![folder.into_any_element(), files.into_any_element()],
                &look,
            ))
            .when(!disks.is_empty(), |column| {
                column.child(FormSection::titled("Cards and disks").rows(disks))
            })
            .when(!recent.is_empty(), |column| {
                column.child(FormSection::titled("Recent").rows(recent))
            });
        div().size_full().flex().flex_col().child(
            ScrollArea::new("start", content)
                .shrinks()
                .gives()
                .under_bar(),
        )
    }
}
