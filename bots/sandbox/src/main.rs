//! kyber-sandbox: write bots/sandbox/out/<bot>.yaml, print one bot's block, or make the host folders.

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use kyber_sandbox::{host_dirs, load, resolve, to_yaml};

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
    if let Some(bot) = args.print {
        print!("{}", to_yaml(&bot, &resolve(&cfg, &bot)?)?);
        return Ok(());
    }
    // Check every bot before writing anything.
    let blocks = cfg
        .bots
        .keys()
        .map(|b| Ok((b.clone(), to_yaml(b, &resolve(&cfg, b)?)?)))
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
