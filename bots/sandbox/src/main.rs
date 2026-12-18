//! kyber-sandbox: write bots/sandbox/out/<bot>.yaml, print one bot's block, or make the host folders.

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use kyber_sandbox::{check_all, host_dirs, load, to_yaml, warnings};

#[derive(Parser)]
#[command(about = "Render each bot's Hermes terminal: block from sandboxes.toml")]
struct Args {
    /// The sandbox matrix
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/sandboxes.toml"))]
    config: PathBuf,
    /// Where the <bot>.yaml files go
    #[arg(long, default_value = concat!(env!("CARGO_MANIFEST_DIR"), "/out"))]
    out: PathBuf,
    /// Print one bot's block instead of writing files
    #[arg(long, value_name = "BOT")]
    print: Option<String>,
    /// Also create the host folders the mounts need
    #[arg(long)]
    mkdirs: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let cfg = load(&args.config)?;
    // Check every bot, alone and against each other, before writing anything.
    let checked = check_all(&cfg)?;
    for w in warnings(&cfg) {
        eprintln!("note: {w}");
    }
    if let Some(bot) = args.print {
        let (_, t) = checked
            .iter()
            .find(|(b, _)| *b == bot)
            .ok_or_else(|| anyhow::anyhow!("no bot '{bot}' in sandboxes.toml"))?;
        print!("{}", to_yaml(&bot, t)?);
        return Ok(());
    }
    let blocks = checked
        .iter()
        .map(|(b, t)| Ok((b.clone(), to_yaml(b, t)?)))
        .collect::<Result<Vec<_>>>()?;
    std::fs::create_dir_all(&args.out)?;
    for (bot, yaml) in &blocks {
        std::fs::write(args.out.join(format!("{bot}.yaml")), yaml)?;
    }
    println!("wrote {} terminal blocks to {}", blocks.len(), args.out.display());
    if args.mkdirs {
        for d in host_dirs(&cfg) {
            std::fs::create_dir_all(&d)?;
            println!("  folder ready: {}", d.display());
        }
    }
    Ok(())
}
