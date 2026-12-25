//! Pictures the app shows, held while they are wanted: a store of them by key,
//! which asks for those it lacks a few at a time, passes over any that have
//! been scrolled past, and lets go of the ones drawn longest ago.

use std::{
    cell::Cell,
    collections::{HashMap, VecDeque},
    hash::Hash,
    pin::Pin,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use koan_kit::app::{image::RenderImage, *};

/// How long until one that could not be had is asked for again.
const AGAIN: Duration = Duration::from_secs(60);

pub type Got = Pin<Box<dyn Future<Output = Option<RenderImage>>>>;

/// With the frame each was last drawn in.
enum Held {
    Coming(Cell<u64>),
    Here(Arc<RenderImage>, Cell<u64>),
    None(Instant),
}

pub enum Picture {
    Coming,
    Here(Arc<RenderImage>),
    None,
}

pub struct Pictures<K> {
    held: HashMap<K, Held>,
    wanted: VecDeque<K>,
    running: usize,
    bytes: usize,
    frame: u64,
    /// The most to ask for at once.
    at_once: usize,
    /// The most the pictures held may take.
    most: usize,
    get: Rc<dyn Fn(&K) -> Got>,
}

impl<K: Clone + Eq + Hash + 'static> Pictures<K> {
    pub fn new(at_once: usize, most: usize, get: impl Fn(&K) -> Got + 'static) -> Self {
        Self {
            held: HashMap::new(),
            wanted: VecDeque::new(),
            running: 0,
            bytes: 0,
            frame: 0,
            at_once,
            most,
            get: Rc::new(get),
        }
    }

    /// The page is about to be drawn again.
    pub fn frame(&mut self) {
        self.frame += 1;
    }

    /// The picture, asked for if it is not here. The view that draws it
    /// observes the store.
    pub fn get(store: &Entity<Self>, key: &K, cx: &mut App) -> Picture {
        let this = store.read(cx);
        match this.held.get(key) {
            Some(Held::Here(image, drawn)) => {
                drawn.set(this.frame);
                return Picture::Here(image.clone());
            }
            Some(Held::Coming(drawn)) => {
                drawn.set(this.frame);
                return Picture::Coming;
            }
            Some(Held::None(at)) if at.elapsed() < AGAIN => return Picture::None,
            Some(Held::None(_)) | None => {}
        }
        store.update(cx, |this, cx| {
            let coming = Held::Coming(Cell::new(this.frame));
            this.held.insert(key.clone(), coming);
            this.wanted.push_back(key.clone());
            this.pump(cx);
        });
        Picture::Coming
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.wanted.clear();
        self.bytes = 0;
        for (_, held) in self.held.drain() {
            if let Held::Here(image, _) = held {
                cx.drop_image(image, None);
            }
        }
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.running < self.at_once
            && let Some(key) = self.wanted.pop_front()
        {
            // One scrolled past since is asked for again if it comes back.
            let past = |drawn: &Cell<u64>| drawn.get() + 1 < self.frame;
            if matches!(self.held.get(&key), Some(Held::Coming(drawn)) if past(drawn)) {
                self.held.remove(&key);
                continue;
            }
            self.running += 1;
            let getting = (self.get)(&key);
            cx.spawn(async move |this, cx| {
                let image = getting.await;
                this.update(cx, |this, cx| {
                    this.running -= 1;
                    this.landed(key, image, cx);
                    this.pump(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    fn landed(&mut self, key: K, image: Option<RenderImage>, cx: &mut Context<Self>) {
        // One nobody waits for any more: the store was cleared.
        if !matches!(self.held.get(&key), Some(Held::Coming(_))) {
            return;
        }
        let held = match image {
            Some(image) => {
                self.bytes += size(&image);
                Held::Here(Arc::new(image), Cell::new(self.frame))
            }
            None => Held::None(Instant::now()),
        };
        self.held.insert(key, held);
        while self.bytes > self.most {
            let here = self.held.iter().filter_map(|(key, held)| match held {
                // What is on screen stays, however much that is.
                Held::Here(_, drawn) if drawn.get() + 1 < self.frame => Some((drawn.get(), key)),
                _ => None,
            });
            let Some((_, oldest)) = here.min_by_key(|(drawn, _)| *drawn) else {
                break;
            };
            let oldest = oldest.clone();
            if let Some(Held::Here(image, _)) = self.held.remove(&oldest) {
                self.bytes -= size(&image);
                cx.drop_image(image, None);
            }
        }
        cx.notify();
    }
}

fn size(image: &RenderImage) -> usize {
    let size = image.size(0);
    size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
}

/// A picture as the renderer takes it, its red and blue the other way round.
pub fn render(mut image: ::image::RgbaImage) -> RenderImage {
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    RenderImage::new(vec![::image::Frame::new(image)])
}
