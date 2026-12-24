//! `photowalker`: geotags photos from walks, at a terminal and for the
//! Lightroom plug-in, which runs it and holds no logic of its own.

mod cache;
mod connect;
mod credentials;
mod files;
mod lightroom;
mod strava;
mod tag;
mod walks;

use std::{
    io::{self, BufRead, IsTerminal},
    process::ExitCode,
};

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

use crate::{
    cache::Cache,
    credentials::{App, Credentials},
    strava::Strava,
    tag::Tag,
    walks::Matching,
};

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
    /// Place photos for another program. Reads lines of id, capture time and,
    /// if known, file, with tabs between; writes lines of `place`, id,
    /// latitude, longitude and altitude, and of `say` and a sentence
    Match(Matching),
    /// Print a shell's completions
    Completions { shell: Shell },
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
        Command::Connect {
            own_app,
            no_browser,
        } => {
            let app = own_app.then(ask_for_app).transpose()?;
            let credentials = connect::connect(&Strava::new()?, app, !no_browser)?;
            println!("{}", connected(&credentials));
        }
        Command::Status => match Credentials::load()? {
            Some(credentials) => println!("{}", connected(&credentials)),
            None => println!("Not connected"),
        },
        Command::Disconnect => {
            // Whether or not they could be deleted, the sign-in goes too.
            let walks = Cache::forget().context("deleting the walks kept from Strava");
            let mut credentials = match Credentials::load() {
                Ok(Some(credentials)) => credentials,
                Ok(None) => {
                    println!("Not connected");
                    return walks;
                }
                // Damaged, it can still hold the app's secret.
                Err(error) => {
                    Credentials::forget()?;
                    return Err(error)
                        .context("forgotten here, but remove it at strava.com/settings/apps too");
                }
            };
            // Forgotten here whatever Strava says, since that was the point.
            let strava = Strava::new()?;
            let revoked = strava
                .renew(&mut credentials)
                .and_then(|()| strava.revoke(&credentials));
            Credentials::forget()?;
            revoked.context("forgotten here, but remove it at strava.com/settings/apps too")?;
            walks?;
            println!("Not connected");
        }
        Command::Tag(tag) => tag.run()?,
        Command::Match(matching) => lightroom::run(&matching)?,
        Command::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "photowalker", &mut io::stdout());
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
