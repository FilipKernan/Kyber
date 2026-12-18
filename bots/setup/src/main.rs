//! kyber-bots: create Kyber's bots as Hermes agents and keep them in sync with bots/profiles.
//!
//!   kyber-bots                    show what would change for every bot (no writes)
//!   kyber-bots apply              create agents, write SOUL.md, merge config.yaml, add cron jobs
//!   kyber-bots apply scout bench  only those bots (with all their instances)
//!
//! The old config.yaml and SOUL.md are kept as *.bak-<time> before any change. Cron jobs
//! from bots.toml are created paused; one that already exists by name is left alone.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Parser, ValueEnum};
use kyber_bots::{Env, all_agents, load_bots, matrix_profiles, sync};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// Show every change, write nothing
    Plan,
    /// Make the changes
    Apply,
}

#[derive(Parser)]
#[command(about = "Create Kyber's bots as Hermes agents and keep them in sync with bots/profiles")]
struct Args {
    #[arg(value_enum, default_value = "plan")]
    mode: Mode,
    /// Only these bots (default: all)
    bots: Vec<String>,
    /// The repo's bots/ folder
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/.."))]
    bots_dir: PathBuf,
    /// bots.toml (default: <bots-dir>/profiles/bots.toml)
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long, env = "HERMES_HOME")]
    hermes_home: Option<PathBuf>,
    #[arg(long, env = "KYBER_HERMES_BIN", default_value = "hermes")]
    hermes_bin: String,
    /// Time zone for cron jobs that don't name one
    #[arg(long, env = "KYBER_TIMEZONE", default_value = "America/Denver")]
    timezone: String,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let bots_dir = std::fs::canonicalize(&args.bots_dir)?;
    let repo = bots_dir.parent().map(PathBuf::from).unwrap_or_else(|| bots_dir.clone());
    let config = args.config.unwrap_or_else(|| bots_dir.join("profiles/bots.toml"));
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let env = Env {
        hermes_home: args.hermes_home.unwrap_or_else(|| home.join(".hermes")),
        hermes_bin: args.hermes_bin,
        timezone: args.timezone,
        bots_dir,
        repo,
    };
    let file = load_bots(&config)?;
    let names: Vec<String> = if args.bots.is_empty() {
        file.bots.keys().cloned().collect()
    } else {
        args.bots
    };
    let unknown: Vec<&str> = names
        .iter()
        .filter(|b| !file.bots.contains_key(*b))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        bail!("unknown bot(s): {}", unknown.join(", "));
    }
    let agents = all_agents(&file)?;
    if let Some(have) = matrix_profiles(&env.repo)? {
        let missing: Vec<&str> = agents
            .iter()
            .filter(|a| !have.contains(a))
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            eprintln!(
                "note: no Matrix account in gateway/accounts.toml for: {} (add one per agent, then run hermes-env)",
                missing.join(", ")
            );
        }
    }
    let dry = args.mode == Mode::Plan;
    for name in &names {
        print!("{}", sync(&env, name, &file.bots[name], dry)?);
    }
    if dry {
        println!("\nNothing was changed. Run `kyber-bots apply` to do it.");
    } else {
        println!("\nDone. Restart the gateway so every agent reloads: hermes gateway restart");
    }
    Ok(())
}
