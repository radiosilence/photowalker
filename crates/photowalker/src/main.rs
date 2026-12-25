//! `photowalker`: geotags photos from walks, at a terminal and for the
//! Lightroom plug-in, which runs it and holds no logic of its own.

mod args;
mod lightroom;
mod report;
mod tag;

use std::{
    io::{self, BufRead, IsTerminal},
    process::ExitCode,
};

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use photowalker::{
    connect::{self, SignIn},
    credentials::{App, Credentials, NotConnected},
    strava::Strava,
};

use crate::{lightroom::Match, tag::Tag};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Geotag photo files. A JPEG, DNG or TIFF has its location written into
    /// it; any other raw file gets an XMP sidecar
    Tag(Tag),
    /// Sign in to Strava
    Connect {
        /// Use a Strava app of your own. Reads its client ID and then its
        /// client secret, a line each
        #[arg(long)]
        own_app: bool,
        /// Print the sign-in page's address without opening it
        #[arg(long)]
        no_browser: bool,
    },
    /// Say whether Strava is connected
    Status,
    /// Give up access to Strava and forget the sign-in
    Disconnect,
    /// Say where photos were taken, for the Lightroom plug-in. To place photo
    /// files yourself, use `photowalker tag`.
    ///
    /// Reads a line for each photo, with tabs between the fields:
    ///
    ///   <id>  <capture time>  <file, if known>
    ///
    /// Then writes a line for each photo it could place, and sentences to show
    /// the user:
    ///
    ///   place  <id>  <latitude>  <longitude>  <altitude, if known>
    ///   say    <sentence>
    #[command(hide = true, verbatim_doc_comment)]
    Match(Match),
    /// Print a shell's completions
    Completions { shell: Shell },
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let hint = if error.is::<NotConnected>() {
                ". In Lightroom, open File > Plug-in Manager > Photowalker; at a terminal, run photowalker connect"
            } else {
                ""
            };
            eprintln!("{error:#}{hint}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<()> {
    match command {
        Command::Connect {
            own_app,
            no_browser,
        } => {
            let app = own_app.then(ask_for_app).transpose()?;
            let strava = Strava::new()?;
            let sign_in = SignIn::start(&strava, app)?;
            eprintln!("Sign in to Strava at {}", sign_in.page());
            if !no_browser {
                open::that_detached(sign_in.page().as_str()).context("opening the browser")?;
            }
            if let Some(credentials) = sign_in.finish(&strava)? {
                println!("{}", connected(&credentials));
            }
        }
        Command::Status => match Credentials::load()? {
            Some(credentials) => println!("{}", connected(&credentials)),
            None => println!("Not connected"),
        },
        Command::Disconnect => {
            connect::disconnect()?;
            println!("Not connected");
        }
        Command::Tag(tag) => tag.run()?,
        Command::Match(asked) => lightroom::run(&asked)?,
        Command::Completions { shell } => {
            // clap would complete a hidden command like any other.
            let all = Cli::command();
            let shown = all.get_subcommands().filter(|one| !one.is_hide_set());
            let mut shown = clap::Command::new("photowalker")
                .version(env!("CARGO_PKG_VERSION"))
                .subcommands(shown.cloned());
            clap_complete::generate(shell, &mut shown, "photowalker", &mut io::stdout());
        }
    }
    Ok(())
}

fn ask_for_app() -> Result<App> {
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
    Ok(App {
        client_id: ask("client ID")?,
        client_secret: ask("client secret")?,
    })
}

fn connected(credentials: &Credentials) -> String {
    match &credentials.name {
        Some(name) => format!("Connected as {name}"),
        None => "Connected".into(),
    }
}
