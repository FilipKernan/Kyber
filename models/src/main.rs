//! kyber-models: fixed model names in front of whatever engine is running.
//!
//!   kyber-models setup [--profile NAME]...   start the proxy, point Hermes and Pi at it, check
//!   kyber-models check                       do the names answer, and do the profiles use them
//!   kyber-models stop                        stop the proxy
//!   kyber-models serve                       run the proxy in the foreground

use std::io::stdout;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use kyber_models::daemon::{Daemon, url};
use kyber_models::setup::{Hermes, check, point_pi};
use kyber_models::{Roster, proxy};

#[derive(Parser)]
#[command(
    version,
    about = "Kyber's fixed model names: kyber-daily, kyber-heavy, kyber-overnight"
)]
struct Cli {
    /// The names and the engine behind each
    #[arg(long, env = "KYBER_ROSTER", default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/roster.yaml"))]
    roster: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the proxy, point the Kyber Hermes profiles and Pi at the names, then check
    Setup {
        /// Also switch this Hermes profile, whatever it uses now
        #[arg(long)]
        profile: Vec<String>,
    },
    /// Do the names answer, and do the profiles use them
    Check,
    /// Stop the proxy
    Stop,
    /// Run the proxy in the foreground
    Serve,
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Every Hermes agent name in bots/profiles/bots.toml.
fn kyber_agents() -> Result<Vec<String>> {
    let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../bots/profiles/bots.toml"));
    kyber_bots::all_agents(&kyber_bots::load_bots(&path)?)
}

fn run(cli: Cli) -> Result<bool> {
    let text = std::fs::read_to_string(&cli.roster).with_context(|| format!("reading {}", cli.roster.display()))?;
    let roster = Roster::parse(&text)?;
    let home = env_path("HOME").context("HOME isn't set")?;
    let daemon = Daemon {
        state: env_path("XDG_STATE_HOME")
            .unwrap_or_else(|| home.join(".local/state"))
            .join("kyber"),
        roster_path: std::path::absolute(&cli.roster)?,
    };
    let hermes = Hermes {
        bin: std::env::var("HERMES_BIN").unwrap_or_else(|_| "hermes".into()),
        home: env_path("HERMES_HOME").unwrap_or_else(|| home.join(".hermes")),
    };
    let url = url(&roster);
    let out = &mut stdout();
    match cli.cmd {
        Cmd::Serve => {
            serve(roster)?;
            Ok(true)
        }
        Cmd::Stop => {
            let was = daemon.stop()?;
            println!(
                "{}",
                if was {
                    "stopped the proxy"
                } else {
                    "no proxy was running"
                }
            );
            Ok(true)
        }
        Cmd::Check => check(&roster, &url, &hermes, &kyber_agents()?, out),
        Cmd::Setup { profile } => {
            if let Some(missing) = profile.iter().find(|p| !hermes.exists(p)) {
                bail!("no Hermes profile named {missing}");
            }
            let mut agents = kyber_agents()?;
            agents.extend(
                profile
                    .iter()
                    .filter(|p| !agents.contains(p))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            println!("== Proxy");
            let did = daemon.start(&roster, &text)?;
            println!("  {did} at {url}");
            println!("== Hermes and Pi");
            for agent in agents.iter().filter(|a| hermes.exists(a)) {
                hermes.point(agent, &roster, &url, profile.contains(agent), out)?;
            }
            if home.join(".pi").is_dir() {
                point_pi(&home.join(".pi/agent"), &roster, &url, out)?;
            } else {
                println!("  Pi: no ~/.pi yet; run setup again after installing it");
            }
            println!("== Check");
            check(&roster, &url, &hermes, &agents, out)
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn serve(roster: Roster) -> Result<()> {
    let listener = tokio::net::TcpListener::bind(&roster.listen)
        .await
        .with_context(|| format!("listening on {}", roster.listen))?;
    println!("kyber-models on http://{}", roster.listen);
    axum::serve(listener, proxy::router(roster)).await?;
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
