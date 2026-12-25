//! The user's connection to Strava: whether there is one, making it in the
//! browser, and giving it up.

use futures::{StreamExt, channel::mpsc};
use koan_kit::app::*;
use photowalker::{
    connect::{self, SignIn, Stop},
    credentials::{App as OwnApp, Credentials},
    strava::Strava,
};

use crate::work::off;

#[derive(Default)]
pub enum State {
    /// Not known yet.
    #[default]
    Looking,
    Off,
    /// The browser has Strava's page, or is about to.
    Asking(Option<SharedString>),
    On {
        name: Option<SharedString>,
        /// Through a Strava app of the user's own.
        own: bool,
    },
    Leaving,
}

#[derive(Default)]
pub struct Account {
    pub state: State,
    pub problem: Option<SharedString>,
    stop: Option<Stop>,
    /// What is under way. Dropping it leaves the work to end by itself. A
    /// sign-in that was cancelled is heard out, in case it was too late to.
    doing: Option<Task<()>>,
}

/// Strava has just been connected or given up, so what it said before is no
/// longer to go by.
pub struct Changed;

impl EventEmitter<Changed> for Account {}

enum Said {
    Page(String, Stop),
    Done(anyhow::Result<Option<Credentials>>),
}

impl Account {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let doing = cx.spawn(async move |this, cx| {
            let found = off(Credentials::load).await;
            this.update(cx, |this, cx| {
                match found {
                    Some(Ok(Some(credentials))) => this.on(&credentials),
                    Some(Err(error)) => this.off(Some(format!("{error:#}"))),
                    Some(Ok(None)) | None => this.off(None),
                }
                cx.notify();
            })
            .ok();
        });
        let mut this = Self::default();
        this.doing = Some(doing);
        this
    }

    pub fn is_on(&self) -> bool {
        matches!(self.state, State::On { .. })
    }

    fn on(&mut self, credentials: &Credentials) {
        self.problem = None;
        self.state = State::On {
            name: credentials.name.clone().map(Into::into),
            own: credentials.app.is_some(),
        };
    }

    fn off(&mut self, problem: Option<String>) {
        self.problem = problem.map(Into::into);
        self.state = State::Off;
    }

    /// Opens Strava's page and waits for its answer. `own` is the user's own
    /// Strava app, in place of photowalker's.
    pub fn connect(&mut self, own: Option<OwnApp>, cx: &mut Context<Self>) {
        self.cancel(cx);
        self.problem = None;
        self.state = State::Asking(None);
        cx.notify();
        let (tell, mut told) = mpsc::unbounded();
        std::thread::spawn(move || {
            let ask = || {
                let strava = Strava::new()?;
                let asking = SignIn::start(&strava, own)?;
                let page = Said::Page(asking.page().to_string(), asking.stopper());
                // Nobody is waiting any more.
                if tell.unbounded_send(page).is_err() {
                    return Ok(None);
                }
                asking.finish(&strava)
            };
            let _ = tell.unbounded_send(Said::Done(ask()));
        });
        self.doing = Some(cx.spawn(async move |this, cx| {
            while let Some(said) = told.next().await {
                let heard = this.update(cx, |this, cx| {
                    let cancelled = !matches!(this.state, State::Asking(_));
                    match said {
                        Said::Page(_, stop) if cancelled => stop.stop(),
                        Said::Page(page, stop) => {
                            cx.open_url(&page);
                            this.stop = Some(stop);
                            this.state = State::Asking(Some(page.into()));
                        }
                        Said::Done(answer) => {
                            this.stop = None;
                            match answer {
                                Ok(Some(credentials)) => {
                                    this.on(&credentials);
                                    cx.emit(Changed);
                                    cx.activate(true);
                                }
                                _ if cancelled => {}
                                Ok(None) => this.off(None),
                                Err(error) => this.off(Some(format!("{error:#}"))),
                            }
                        }
                    }
                    cx.notify();
                });
                if heard.is_err() {
                    return;
                }
            }
        }));
    }

    /// Stops waiting for the browser.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = self.stop.take() {
            stop.stop();
        }
        if matches!(self.state, State::Asking(_)) {
            self.off(None);
            cx.notify();
        }
    }

    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.state = State::Leaving;
        cx.notify();
        self.doing = Some(cx.spawn(async move |this, cx| {
            let done = off(|| {
                // A walk being read may be renewing the same sign-in.
                let _alone = crate::roll::STRAVA.lock();
                connect::disconnect()
            })
            .await;
            this.update(cx, |this, cx| {
                let problem = done.and_then(Result::err);
                this.off(problem.map(|error| format!("{error:#}")));
                cx.emit(Changed);
                cx.notify();
            })
            .ok();
        }));
    }
}

impl Drop for Account {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.stop();
        }
    }
}
