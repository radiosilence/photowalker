//! `photowalker`: finds where photos were taken from walks on Strava. The
//! Lightroom plug-in runs it and holds no logic of its own; it works at a
//! terminal too.
//!
//! Lines and tabs go in and out rather than JSON, because Lightroom's Lua has
//! no JSON parser.

mod clock;
mod connect;
mod credentials;
mod matching;
mod strava;
mod track;

use std::{
    io::{self, BufRead, IsTerminal, Write},
    process::ExitCode,
};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use jiff::tz::TimeZone;

use crate::{
    clock::Clock,
    credentials::{App, Credentials},
    matching::{Options, Photo},
    strava::Strava,
};

#[derive(Parser)]
#[command(version, about = "Geotags photos from walks on Strava")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in to Strava. Reads the app's client ID and then its client
    /// secret, a line each
    Connect {
        /// Print the sign-in page's address without opening it
        #[arg(long)]
        no_browser: bool,
    },
    /// Say whether Strava is connected
    Status,
    /// Give up access to Strava and forget the sign-in
    Disconnect,
    /// Place photos. Reads `<id> TAB <capture time>` lines; writes
    /// `place TAB <id> TAB <latitude> TAB <longitude> TAB <altitude>` lines
    /// and what happened as `say TAB <text>` lines
    Match {
        /// The camera's clock: auto, walk (the walk's local time), home (this
        /// computer's time zone) or an offset such as +02:00
        #[arg(long, default_value = "auto", allow_hyphen_values = true)]
        clock: String,
        /// How many seconds fast the camera's clock ran; negative for slow
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        fast: i32,
        /// How many seconds from a recorded point a photo may be
        #[arg(long, default_value_t = 300)]
        slack: u32,
    },
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Connect { no_browser } => {
            let mut lines = io::stdin().lock().lines();
            let mut ask = |what: &str| -> Result<String> {
                if io::stdin().is_terminal() {
                    eprintln!("{what}:");
                }
                let line = lines.next().transpose()?.unwrap_or_default();
                match line.trim() {
                    "" => bail!("the {what} is missing"),
                    line => Ok(line.to_owned()),
                }
            };
            let app = App {
                client_id: ask("client ID")?,
                client_secret: ask("client secret")?,
            };
            let credentials = connect::connect(&Strava::new()?, app, !no_browser)?;
            println!("{}", connected(&credentials));
        }
        Command::Status => match Credentials::load()? {
            Some(credentials) => println!("{}", connected(&credentials)),
            None => println!("Not connected"),
        },
        Command::Disconnect => {
            let Some(mut credentials) = Credentials::load()? else {
                println!("Not connected");
                return Ok(());
            };
            // Forgotten here whatever Strava says, since that was the point.
            let strava = Strava::new()?;
            let revoked = strava
                .renew(&mut credentials)
                .and_then(|()| strava.revoke(&credentials));
            Credentials::forget()?;
            revoked.context("forgotten here, but remove it at strava.com/settings/apps too")?;
            println!("Not connected");
        }
        Command::Match { clock, fast, slack } => {
            let options = Options {
                clock: Clock::parse(&clock)?,
                fast_ms: i64::from(fast) * 1000,
                slack_ms: i64::from(slack) * 1000,
                home: TimeZone::system(),
            };
            place(&options)?;
        }
    }
    Ok(())
}

fn connected(credentials: &Credentials) -> String {
    match &credentials.name {
        Some(name) => format!("Connected as {name}"),
        None => "Connected".into(),
    }
}

fn place(options: &Options) -> Result<()> {
    let mut photos = Vec::new();
    let mut undated = 0;
    for line in io::stdin().lock().lines() {
        let line = line?;
        let (id, time) = line
            .split_once('\t')
            .with_context(|| format!("{line:?} is not an id, a tab and a time"))?;
        match clock::wall(time) {
            Ok(wall) => photos.push(Photo {
                id: id.to_owned(),
                wall,
            }),
            Err(_) => undated += 1,
        }
    }

    let mut credentials = Credentials::required()?;
    let strava = Strava::new()?;
    let walks = match matching::window(&photos) {
        Some((after, before)) => {
            strava.renew(&mut credentials)?;
            strava.walks(&credentials, after, before)?
        }
        None => Vec::new(),
    };
    let outcome = matching::place(&photos, &walks, options, |walk| {
        strava.track(&credentials, walk)
    })?;

    let mut out = io::stdout().lock();
    for (id, place) in &outcome.placed {
        let altitude = place
            .altitude
            .map(|a| format!("{a:.1}"))
            .unwrap_or_default();
        writeln!(
            out,
            "place\t{id}\t{:.7}\t{:.7}\t{altitude}",
            place.latitude, place.longitude
        )?;
    }
    for line in outcome.summary.lines() {
        writeln!(out, "say\t{}", line.replace('\t', " "))?;
    }
    if undated > 0 && !photos.is_empty() {
        writeln!(out, "say\t{undated} more had no capture time.")?;
    }
    Ok(())
}
