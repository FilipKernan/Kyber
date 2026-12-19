use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;

/// Kyber rig monitor: plain checks, no LLM.
///
/// Watches GPU temps (core + HBM), VRAM, ECC errors, PCIe link, disk space,
/// pinned driver/CUDA versions, and whether the expected models are loaded on
/// the local endpoint. Sends an alert when a check starts failing and again when
/// it clears, so a stuck problem doesn't spam your phone.
///
///   kyber-monitor --once                 # cron / systemd timer
///   kyber-monitor --interval 60
///   kyber-monitor --once --dry-run
#[derive(Parser)]
#[command(name = "kyber-monitor", verbatim_doc_comment)]
struct Args {
    /// default: config.toml next to this crate's source (rig/monitor/config.toml)
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/config.toml"))]
    config: PathBuf,
    /// default: ~/.local/state/kyber-monitor/active.json
    #[arg(long)]
    state: Option<PathBuf>,
    /// one pass, exit code 0 ok / 1 warn / 2 crit
    #[arg(long, conflicts_with = "interval")]
    once: bool,
    /// seconds between passes
    #[arg(long)]
    interval: Option<u64>,
    /// print only; don't send or save state
    #[arg(long)]
    dry_run: bool,
}

fn main() -> ExitCode {
    let a = Args::parse();
    let state = a.state.unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        home.join(".local/state/kyber-monitor/active.json")
    });
    let result = kyber_monitor::load_config(&a.config).and_then(|cfg| {
        let mut out = std::io::stdout();
        match a.interval.filter(|&s| s > 0) {
            Some(secs) => loop {
                if let Err(e) = kyber_monitor::run_once(&cfg, &state, a.dry_run, &mut out) {
                    eprintln!("error: {e:#}");
                }
                std::thread::sleep(Duration::from_secs(secs));
            },
            None => kyber_monitor::run_once(&cfg, &state, a.dry_run, &mut out),
        }
    });
    match result {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(1)
        }
    }
}
