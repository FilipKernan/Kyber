//! The tool matrix in `tools.toml`: which bot sees which tool, and which calls ask first.
//!
//! Parsing is strict: unknown keys, unknown servers, malformed `server:tool` entries,
//! a tool in both tiers, and a ready server with no URL are all load errors, so a typo
//! fails before anything is rendered instead of quietly widening or narrowing a bot.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Metamcp,
    Docker,
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Backend::Metamcp => "metamcp",
            Backend::Docker => "docker",
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Gateway {
    pub backend: Backend,
    pub metamcp_url: String,
    pub docker_host: String,
    pub docker_base_port: u16,
    pub key_env: String,
    pub ask_key_env: String,
}

impl Default for Gateway {
    fn default() -> Self {
        Gateway {
            backend: Backend::Metamcp,
            metamcp_url: "http://127.0.0.1:12008/metamcp".into(),
            docker_host: "127.0.0.1".into(),
            docker_base_port: 8811,
            key_env: "KYBER_MCP_KEY".into(),
            ask_key_env: "KYBER_MCP_ASK_KEY".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Ready,
    Later,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    #[serde(default)]
    pub status: Status,
    pub title: Option<String>,
    /// How MetaMCP (on the kyber-mcp network) reaches the server.
    pub url: Option<String>,
    /// How the Docker MCP Gateway (on the host) reaches it. Falls back to `url`.
    pub host_url: Option<String>,
}

impl Server {
    pub fn title<'a>(&'a self, name: &'a str) -> &'a str {
        self.title.as_deref().unwrap_or(name)
    }
}

/// One `server:tool` entry. `tool == "*"` means every tool of that server.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ToolRef {
    pub server: String,
    pub tool: String,
}

impl fmt::Display for ToolRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.server, self.tool)
    }
}

impl<'de> Deserialize<'de> for ToolRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        match s.split_once(':') {
            Some((server, tool)) if !server.is_empty() && !tool.is_empty() => Ok(ToolRef {
                server: server.to_string(),
                tool: tool.to_string(),
            }),
            _ => Err(serde::de::Error::custom(format!("'{s}' must be server:tool"))),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bot {
    /// Hermes agent name; defaults to the bot's own name.
    pub profile: Option<String>,
    #[serde(default)]
    pub tools: Vec<ToolRef>,
    #[serde(default)]
    pub ask: Vec<ToolRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Runs without asking. Hermes `trust: full`.
    Plain,
    /// Waits for approval. Hermes `trust: untrusted`, denied in cron.
    Ask,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Matrix {
    #[serde(default)]
    pub gateway: Gateway,
    #[serde(default)]
    pub servers: BTreeMap<String, Server>,
    #[serde(default)]
    pub bots: BTreeMap<String, Bot>,
}

/// One gateway endpoint: a bot's tier with at least one ready tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub bot: String,
    pub tier: Tier,
    pub name: String,
    pub tools: Vec<ToolRef>,
    /// Docker backend only: the port this endpoint's gateway listens on.
    pub port: u16,
}

impl Matrix {
    pub fn load(path: &Path) -> Result<Matrix> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Matrix::parse(&text).with_context(|| format!("in {}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Matrix> {
        let m: Matrix = toml::from_str(text)?;
        m.check()?;
        Ok(m)
    }

    fn check(&self) -> Result<()> {
        for (name, s) in &self.servers {
            if s.status == Status::Ready && s.url.is_none() {
                bail!("server '{name}' is ready but has no url");
            }
        }
        for (bot, spec) in &self.bots {
            for entry in spec.tools.iter().chain(&spec.ask) {
                if !self.servers.contains_key(&entry.server) {
                    bail!("{bot}: unknown server '{}' in '{entry}'", entry.server);
                }
            }
            let plain: BTreeSet<_> = spec.tools.iter().collect();
            let both: Vec<String> = spec
                .ask
                .iter()
                .filter(|e| plain.contains(e))
                .map(|e| e.to_string())
                .collect();
            if !both.is_empty() {
                bail!("{bot}: in both tiers: {both:?}");
            }
        }
        Ok(())
    }

    pub fn profile_of<'a>(&'a self, bot: &'a str) -> &'a str {
        self.bots.get(bot).and_then(|b| b.profile.as_deref()).unwrap_or(bot)
    }

    /// Entries whose server is ready; `later` servers are dropped.
    fn ready(&self, entries: &[ToolRef]) -> Vec<ToolRef> {
        entries
            .iter()
            .filter(|e| self.servers[&e.server].status == Status::Ready)
            .cloned()
            .collect()
    }

    /// One endpoint per bot tier that has at least one ready tool, in a stable order
    /// (bots by name, plain before ask), with docker ports counting up from the base.
    pub fn endpoints(&self) -> Vec<Endpoint> {
        let mut eps = Vec::new();
        for (bot, spec) in &self.bots {
            for (tier, entries, suffix) in [(Tier::Plain, &spec.tools, ""), (Tier::Ask, &spec.ask, "-ask")] {
                let tools = self.ready(entries);
                if !tools.is_empty() {
                    eps.push(Endpoint {
                        bot: bot.clone(),
                        tier,
                        name: format!("kyber-{bot}{suffix}"),
                        tools,
                        port: 0,
                    });
                }
            }
        }
        for (i, ep) in eps.iter_mut().enumerate() {
            ep.port = self.gateway.docker_base_port + i as u16;
        }
        eps
    }

    pub fn key_env(&self, tier: Tier) -> &str {
        match tier {
            Tier::Plain => &self.gateway.key_env,
            Tier::Ask => &self.gateway.ask_key_env,
        }
    }

    pub fn later_servers(&self) -> Vec<&str> {
        self.servers
            .iter()
            .filter(|(_, s)| s.status == Status::Later)
            .map(|(n, _)| n.as_str())
            .collect()
    }
}
