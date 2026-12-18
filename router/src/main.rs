//! kyber-route: the routing log for the Laya router (build step 7 scaffold).
//!
//!   kyber-route harvest               pull your messages to bots from Matrix into the log
//!   kyber-route add "<text>" --bot scout [--heavy yes|no]     a labelled example by hand
//!   kyber-route label <id> [--bot X] [--heavy yes|no]         fix or complete an entry
//!   kyber-route route "<text>" [--log]                         baseline guess from the local model
//!   kyber-route eval [--limit N]      baseline accuracy on what's logged
//!   kyber-route stats                 counts per bot, and whether there's enough to fine-tune
//!   kyber-route export [--out DIR]    train.jsonl + eval.jsonl in chat fine-tune format
//!
//! The log is ~/kyber/routing/decisions.jsonl (KYBER_ROUTING_DIR), one JSON object per line,
//! private to you (mode 600). It holds your own messages, so it stays on the rig.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use kyber_route::*;

#[derive(Parser)]
#[command(version, about = "Routing log for the Laya router: harvest, label, baseline, export")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Pull your messages to bots from Matrix into the log
    Harvest,
    /// Add a labelled example by hand
    Add {
        text: String,
        #[arg(long)]
        bot: String,
        /// yes or no
        #[arg(long)]
        heavy: Option<String>,
    },
    /// Fix or complete an entry
    Label {
        id: String,
        #[arg(long)]
        bot: Option<String>,
        /// yes or no
        #[arg(long)]
        heavy: Option<String>,
    },
    /// Ask the baseline (local model + bot descriptions) where one message should go
    Route {
        text: String,
        /// Keep the guess in the log
        #[arg(long)]
        log: bool,
    },
    /// Baseline accuracy on what's logged
    Eval {
        /// Only the last N labelled entries
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Counts per bot, and whether there's enough to fine-tune
    Stats,
    /// train.jsonl + eval.jsonl in chat fine-tune format
    Export {
        /// Default: <routing dir>/export
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 0.2)]
        eval_frac: f64,
        /// Entries whose heavy you never set: export as false, or leave out
        #[arg(long, value_enum, default_value = "false")]
        heavy_unknown: HeavyUnknown,
    },
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum HeavyUnknown {
    False,
    Skip,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn check_bot(bots: &Bots, bot: &str) -> Result<()> {
    if !bots.contains_key(bot) {
        let names: Vec<&str> = bots.keys().map(String::as_str).collect();
        bail!("unknown bot {bot}; one of {}", names.join(", "));
    }
    Ok(())
}

fn new_id(prefix: &str, text: &str) -> String {
    use sha1::{Digest, Sha1};
    let h: String = Sha1::digest(format!("{text}|{}", now()))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{prefix}-{}", &h[..12])
}

fn run(cli: Cli) -> Result<()> {
    let cfg = Config::from_env()?;
    let bots = load_bots(&cfg.bots_toml)?;
    match cli.cmd {
        Cmd::Harvest => {
            let (added, skipped) = harvest(&cfg, &bots)?;
            println!("added {added} messages; skipped {skipped} that went to no bot or several");
        }
        Cmd::Add { text, bot, heavy } => {
            check_bot(&bots, &bot)?;
            let mut rows = read_log(&cfg)?;
            let id = new_id("manual", &text);
            rows.push(record(
                id.clone(),
                text,
                "manual",
                Some(bot),
                yes_no(heavy.as_deref()),
                catalog_hash(&bots),
            ));
            write_log(&cfg, &rows)?;
            println!("{id}");
        }
        Cmd::Label { id, bot, heavy } => {
            let mut rows = read_log(&cfg)?;
            let Some(hit) = rows.iter_mut().find(|r| r.id == id) else {
                bail!("no entry {id}")
            };
            if let Some(bot) = bot {
                check_bot(&bots, &bot)?;
                hit.bot = Some(bot);
            }
            if heavy.is_some() {
                hit.heavy = yes_no(heavy.as_deref());
            }
            let shown = serde_json::to_string(hit)?;
            write_log(&cfg, &rows)?;
            println!("{shown}");
        }
        Cmd::Route { text, log } => {
            let guess = baseline(&cfg, &text, &bots)?;
            println!("{}", serde_json::to_string(&guess)?);
            if log {
                let mut rows = read_log(&cfg)?;
                let rec = record(new_id("router", &text), text, "router", None, None, catalog_hash(&bots));
                rows.push(Record {
                    router: Some(guess),
                    ..rec
                });
                write_log(&cfg, &rows)?;
            }
        }
        Cmd::Eval { limit } => {
            let mut rows = read_log(&cfg)?;
            let mut idx: Vec<usize> = (0..rows.len()).filter(|&i| is_labelled(&rows[i], &bots)).collect();
            if let Some(n) = limit.filter(|&n| n > 0) {
                idx = idx.split_off(idx.len().saturating_sub(n));
            }
            if idx.is_empty() {
                bail!("nothing labelled yet; run harvest or add");
            }
            let (mut hits, mut heavy_hits, mut heavy_n) = (0, 0, 0);
            let mut misses: Vec<((String, String), usize)> = vec![];
            for &i in &idx {
                let g = baseline(&cfg, &rows[i].text, &bots)?;
                let r = &mut rows[i];
                if g.bot == r.bot {
                    hits += 1;
                } else {
                    let key = (
                        r.bot.clone().unwrap_or_default(),
                        g.bot.clone().unwrap_or_else(|| "nothing".into()),
                    );
                    match misses.iter_mut().find(|(k, _)| *k == key) {
                        Some((_, n)) => *n += 1,
                        None => misses.push((key, 1)),
                    }
                }
                if let Some(h) = r.heavy {
                    heavy_n += 1;
                    heavy_hits += usize::from(g.heavy == Some(h));
                }
                r.router = Some(g);
            }
            write_log(&cfg, &rows)?; // keeps the latest guesses next to your labels
            let n = idx.len();
            println!("bot: {hits}/{n} right ({:.0}%)", 100.0 * hits as f64 / n as f64);
            if heavy_n > 0 {
                println!("heavy: {heavy_hits}/{heavy_n} right");
            }
            misses.sort_by_key(|m| std::cmp::Reverse(m.1)); // stable: ties keep first-seen order
            for ((want, got), n) in misses.into_iter().take(5) {
                println!("  {n}x went to {got} instead of {want}");
            }
        }
        Cmd::Stats => {
            let rows = read_log(&cfg)?;
            let data: Vec<&Record> = rows.iter().filter(|r| is_labelled(r, &bots)).collect();
            let per = |b: &str| data.iter().filter(|r| r.bot.as_deref() == Some(b)).count();
            let with_heavy = data.iter().filter(|r| r.heavy.is_some()).count();
            println!(
                "{} entries, {} labelled, {with_heavy} with heavy set",
                rows.len(),
                data.len()
            );
            for b in bots.keys() {
                let n = per(b);
                let mark = if n >= cfg.min_per_bot {
                    "ok".to_string()
                } else {
                    format!("needs {} more", cfg.min_per_bot - n)
                };
                println!("  {b:<11} {n:>4}  {mark}");
            }
            let cats: BTreeSet<&str> = data.iter().map(|r| r.catalog.as_str()).collect();
            if cats.len() > 1 {
                println!(
                    "note: examples span {} versions of the bot descriptions; export uses today's",
                    cats.len()
                );
            }
            if bots.keys().all(|b| per(b) >= cfg.min_per_bot) {
                println!("ready to fine-tune");
            } else {
                println!(
                    "not ready: aim for {} per bot (KYBER_ROUTING_MIN_PER_BOT)",
                    cfg.min_per_bot
                );
            }
        }
        Cmd::Export {
            out,
            eval_frac,
            heavy_unknown,
        } => {
            let rows = read_log(&cfg)?;
            let out = out.unwrap_or_else(|| cfg.dir.join("export"));
            let (nt, ne, unknown) = export(&rows, &bots, &out, eval_frac, heavy_unknown == HeavyUnknown::Skip)?;
            let note = if unknown > 0 {
                format!(" ({unknown} with unknown heavy exported as false)")
            } else {
                String::new()
            };
            println!("{}/train.jsonl: {nt}, eval.jsonl: {ne}{note}", out.display());
        }
    }
    Ok(())
}
