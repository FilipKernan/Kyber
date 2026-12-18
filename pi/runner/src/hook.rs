//! Pre-commit backstop for agent commits (`KYBER_AGENT=1`, set by `kyber-task pi`).
//!
//! Pi's zone gate checks edit and write tools, but a shell command can write any file, so
//! this re-checks what is actually staged:
//! - Own-zone files change only in 02_scaffold with an approved spec (`KYBER_SPEC_APPROVED=1`)
//! - no HUMAN-OWNED region is changed or removed (compared with HEAD)
//! - zones.yaml isn't changed

use std::path::Path;
use std::process::{Command, Output};

use anyhow::{Context, Result};

use crate::zones::{Zone, load_zones, regions_broken, zone_of};

fn git(dir: &Path, args: &[&str]) -> Result<Output> {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .context("running git")
}

/// Problems with the staged change in the repo at `dir`, for an agent at `stage`.
pub fn pre_commit_problems(dir: &Path, stage: &str, spec_ok: bool) -> Result<Vec<String>> {
    let top = String::from_utf8_lossy(&git(dir, &["rev-parse", "--show-toplevel"])?.stdout)
        .trim()
        .to_owned();
    let top = Path::new(&top);
    let zones = load_zones(top);
    let mut problems = vec![];
    let staged = git(top, &["diff", "--cached", "--name-status", "--no-renames"])?;
    for row in String::from_utf8_lossy(&staged.stdout).lines() {
        let (status, rel) = row.split_once('\t').unwrap_or((row, ""));
        if rel == "zones.yaml" {
            problems.push("zones.yaml is yours to change".to_owned());
            continue;
        }
        if zone_of(&zones, rel) == Zone::Own && !(stage == "02_scaffold" && spec_ok) {
            let stage = if stage.is_empty() { "?" } else { stage };
            let spec = if spec_ok { "approved" } else { "not approved" };
            problems.push(format!("{rel} is Own-zone (stage {stage}, spec {spec})"));
            continue;
        }
        let before = git(top, &["show", &format!("HEAD:{rel}")])?;
        if !before.status.success() {
            continue; // new file: any regions in it are new
        }
        let after = if status.starts_with('D') {
            String::new()
        } else {
            String::from_utf8_lossy(&git(top, &["show", &format!(":{rel}")])?.stdout).into_owned()
        };
        let broken = regions_broken(&String::from_utf8_lossy(&before.stdout), &after);
        if !broken.is_empty() {
            problems.push(format!(
                "{rel}: HUMAN-OWNED region(s) changed or removed: {}",
                broken.join(", ")
            ));
        }
    }
    Ok(problems)
}
