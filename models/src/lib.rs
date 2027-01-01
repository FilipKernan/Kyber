//! Kyber's fixed model names.

use std::collections::BTreeMap;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

pub const NAMES: [&str; 3] = ["kyber-daily", "kyber-heavy", "kyber-overnight"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roster {
    pub listen: String,
    pub names: BTreeMap<String, Slot>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub backend: Option<String>,
    pub model: Option<String>,
    pub context: Option<u64>,
    pub unavailable: Option<String>,
    pub pin: Option<BTreeMap<String, String>>,
}

impl Roster {
    pub fn parse(text: &str) -> Result<Roster> {
        let roster: Roster = serde_norway::from_str(text).map_err(|e| anyhow!("in roster.yaml: {e}"))?;
        if let Some(name) = roster.names.keys().find(|n| !NAMES.contains(&n.as_str())) {
            bail!("roster.yaml: unknown name {name}; the names are {}", NAMES.join(", "));
        }
        for name in NAMES {
            let slot = roster
                .names
                .get(name)
                .with_context(|| format!("roster.yaml: {name} is missing"))?;
            if slot.backend.is_some() == slot.unavailable.is_some() {
                bail!("roster.yaml: {name} needs exactly one of backend or unavailable");
            }
        }
        Ok(roster)
    }
}

pub mod daemon;
pub mod proxy;
pub mod setup;
