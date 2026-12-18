//! Creates Kyber's bots as Hermes agents and keeps them in sync with `bots/profiles`.
//!
//! Per bot, `config.yaml` gets these layers, in order:
//! 1. `profiles/common.yaml`: approvals, no cron-made cron, memory
//! 2. `sandbox/out/<bot>.yaml`: step 4 Docker sandbox, if rendered
//! 3. `../mcp/out/hermes/<bot>.yaml`: step 3 MCP tools, if rendered
//! 4. `profiles/<bot>/overlay.yaml`: bot-specific extras
//!
//! Maps merge key by key; lists are replaced, except `approvals.deny`, which is the union.
//!
//! `SOUL.md` is the bot's own `profiles/<bot>/SOUL.md`, then the shared `profiles/RULES.md`,
//! then a line naming the agent. A bot with `instances = N` gets N agents (`bench`, `bench-2`, ...)
//! with the same persona and config but their own memory; cron jobs go to the first one only.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_norway::{Mapping, Value};

/// Lists that are joined rather than replaced when layers merge.
const UNION_LISTS: [&[&str]; 1] = [&["approvals", "deny"]];

/// Most agents one bot may have.
pub const MAX_INSTANCES: u32 = 8;

const MANAGED_HEADER: &str = "# Managed in part by Kyber's kyber-bots; edits to managed keys are overwritten.\n";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotsFile {
    pub bots: BTreeMap<String, Bot>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bot {
    /// Hermes agent name; the bot's own name if left out.
    pub agent: Option<String>,
    pub description: String,
    /// How many agents run this bot (default 1). Each has its own memory and Matrix account.
    #[serde(default = "one")]
    pub instances: u32,
    #[serde(default)]
    pub cron: Vec<CronJob>,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CronJob {
    pub name: String,
    pub schedule: String,
    pub prompt: String,
    pub deliver: Option<String>,
    pub timezone: Option<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    pub workdir: Option<String>,
}

/// Where things live and what to run.
#[derive(Debug, Clone)]
pub struct Env {
    /// The repo's `bots/` folder.
    pub bots_dir: PathBuf,
    /// The repo root.
    pub repo: PathBuf,
    pub hermes_home: PathBuf,
    pub hermes_bin: String,
    pub timezone: String,
}

pub fn load_bots(path: &Path) -> Result<BotsFile> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let file: BotsFile = toml::from_str(&text).with_context(|| format!("in {}", path.display()))?;
    for (name, bot) in &file.bots {
        if bot.description.trim().is_empty() {
            bail!("bots.{name}: description is empty");
        }
        if !(1..=MAX_INSTANCES).contains(&bot.instances) {
            bail!("bots.{name}: instances must be 1 to {MAX_INSTANCES}");
        }
        for job in &bot.cron {
            if job.name.trim().is_empty() || job.schedule.trim().is_empty() || job.prompt.trim().is_empty() {
                bail!("bots.{name}: every cron job needs a name, a schedule and a prompt");
            }
        }
    }
    Ok(file)
}

impl Bot {
    pub fn agent<'a>(&'a self, bot: &'a str) -> &'a str {
        self.agent.as_deref().unwrap_or(bot)
    }

    /// One Hermes agent name per instance: `bench`, `bench-2`, `bench-3`, ...
    pub fn agents(&self, bot: &str) -> Vec<String> {
        let base = self.agent(bot);
        (1..=self.instances)
            .map(|i| {
                if i == 1 {
                    base.to_string()
                } else {
                    format!("{base}-{i}")
                }
            })
            .collect()
    }
}

/// Every agent name across all bots, checked for clashes (e.g. a bot named `bench-2`).
pub fn all_agents(file: &BotsFile) -> Result<Vec<String>> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = vec![];
    for (name, bot) in &file.bots {
        for agent in bot.agents(name) {
            if !seen.insert(agent.clone()) {
                bail!("agent name {agent} is used twice (check bots.{name})");
            }
            out.push(agent);
        }
    }
    Ok(out)
}

/// Hermes agents that have a Matrix account in `gateway/accounts.toml` (step 2), if that file exists.
pub fn matrix_profiles(repo: &Path) -> Result<Option<Vec<String>>> {
    let path = repo.join("gateway/accounts.toml");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let doc: toml::Table = toml::from_str(&text).with_context(|| format!("in {}", path.display()))?;
    let accounts = doc
        .get("account")
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(Some(
        accounts
            .iter()
            .filter_map(|a| a.get("profile")?.as_str().map(String::from))
            .collect(),
    ))
}

/// The SOUL.md an agent gets: the bot's persona, the shared rules, and its own name.
pub fn soul_text(env: &Env, bot_name: &str, bot: &Bot, agent: &str) -> Result<String> {
    let read = |p: PathBuf| std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()));
    let own = read(env.bots_dir.join("profiles").join(bot_name).join("SOUL.md"))?;
    let rules = read(env.bots_dir.join("profiles/RULES.md"))?;
    let mut out = format!(
        "{}\n\n{}\n\nYour Hermes agent name is `{agent}`.",
        own.trim_end(),
        rules.trim_end()
    );
    if bot.instances > 1 {
        out.push_str(&format!(
            " You are one of {} agents running this persona; they may hold different memories.",
            bot.instances
        ));
    }
    out.push('\n');
    Ok(out)
}

impl Env {
    pub fn agent_dir(&self, agent: &str) -> PathBuf {
        if agent == "default" {
            self.hermes_home.clone()
        } else {
            self.hermes_home.join("profiles").join(agent)
        }
    }

    /// The four config layers for a bot, in merge order.
    pub fn layers(&self, bot: &str) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("common", self.bots_dir.join("profiles/common.yaml")),
            ("sandbox", self.bots_dir.join("sandbox/out").join(format!("{bot}.yaml"))),
            ("mcp", self.repo.join("mcp/out/hermes").join(format!("{bot}.yaml"))),
            ("overlay", self.bots_dir.join("profiles").join(bot).join("overlay.yaml")),
        ]
    }

    pub fn cron_create_cmd(&self, agent: &str, job: &CronJob) -> Vec<String> {
        let mut cmd: Vec<String> = [
            self.hermes_bin.as_str(),
            "-p",
            agent,
            "cron",
            "create",
            &job.schedule,
            &job.prompt,
            "--name",
            &job.name,
            "--deliver",
            job.deliver.as_deref().unwrap_or("matrix"),
            "--timezone",
            job.timezone.as_deref().unwrap_or(&self.timezone),
            "--paused",
            "--paused-reason",
            "Created by Kyber setup; resume when ready",
        ]
        .map(String::from)
        .into();
        for skill in &job.skills {
            cmd.extend(["--skill".into(), skill.clone()]);
        }
        if let Some(dir) = &job.workdir {
            cmd.extend(["--workdir".into(), dir.clone()]);
        }
        cmd
    }

    /// Names of the agent's cron jobs, from Hermes' `cron/jobs.json`.
    pub fn existing_job_names(&self, agent: &str) -> Vec<String> {
        let path = self.agent_dir(agent).join("cron/jobs.json");
        let Some(data) = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            return vec![];
        };
        let jobs = match &data {
            serde_json::Value::Object(o) => o.get("jobs").cloned().unwrap_or(data.clone()),
            other => other.clone(),
        };
        jobs.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|j| j.get("name")?.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Merges `over` into `base`: maps key by key, lists replaced, except the union lists.
pub fn deep_merge(base: &Mapping, over: &Mapping) -> Mapping {
    merge_at(base, over, &mut Vec::new())
}

fn merge_at(base: &Mapping, over: &Mapping, path: &mut Vec<String>) -> Mapping {
    let mut out = base.clone();
    for (k, v) in over {
        path.push(k.as_str().unwrap_or_default().to_owned());
        let merged = match (out.get(k), v) {
            (Some(Value::Mapping(b)), Value::Mapping(o)) => Value::Mapping(merge_at(b, o, path)),
            (Some(Value::Sequence(b)), Value::Sequence(o)) if UNION_LISTS.iter().any(|u| path.iter().eq(u.iter())) => {
                let mut joined = b.clone();
                joined.extend(o.iter().filter(|x| !b.contains(x)).cloned());
                Value::Sequence(joined)
            }
            _ => v.clone(),
        };
        out.insert(k.clone(), merged);
        path.pop();
    }
    out
}

/// A YAML file as a map; a missing or empty file is an empty map.
pub fn read_yaml(path: &Path) -> Result<Mapping> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(Mapping::new());
    };
    match serde_norway::from_str::<Value>(&text).with_context(|| format!("parsing {}", path.display()))? {
        Value::Null => Ok(Mapping::new()),
        Value::Mapping(m) => Ok(m),
        _ => Err(anyhow!("{} must hold a YAML map", path.display())),
    }
}

pub fn dump(m: &Mapping) -> Result<String> {
    if m.is_empty() {
        return Ok("{}\n".into());
    }
    Ok(serde_norway::to_string(m)?)
}

/// The merged config and the names of the layers that exist.
pub fn desired_config(env: &Env, bot: &str, current: &Mapping) -> Result<(Mapping, Vec<&'static str>)> {
    let mut cfg = current.clone();
    let mut used = vec![];
    for (name, path) in env.layers(bot) {
        if path.exists() {
            cfg = deep_merge(&cfg, &read_yaml(&path)?);
            used.push(name);
        }
    }
    Ok((cfg, used))
}

fn backup(path: &Path) -> Result<()> {
    if path.exists() {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let name = format!("{}.bak-{stamp}", path.file_name().unwrap_or_default().to_string_lossy());
        std::fs::copy(path, path.with_file_name(name))?;
    }
    Ok(())
}

fn show(cmd: &[String]) -> String {
    cmd.iter()
        .map(|c| {
            if c.contains(' ') {
                serde_json::Value::from(c.as_str()).to_string()
            } else {
                c.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn run(cmd: &[String], dry: bool, out: &mut String) -> Result<()> {
    out.push_str(&format!("  $ {}\n", show(cmd)));
    if !dry {
        let status = Command::new(&cmd[0])
            .args(&cmd[1..])
            .status()
            .with_context(|| format!("running {}", cmd[0]))?;
        if !status.success() {
            bail!("{} failed ({status})", show(cmd));
        }
    }
    Ok(())
}

/// Plans (`dry`) or applies every agent of one bot: SOUL.md, config.yaml and cron jobs. Returns what it did.
pub fn sync(env: &Env, name: &str, bot: &Bot, dry: bool) -> Result<String> {
    let mut out = String::new();
    for (i, agent) in bot.agents(name).iter().enumerate() {
        out.push_str(&sync_agent(env, name, bot, agent, i == 0, dry)?);
    }
    Ok(out)
}

fn sync_agent(env: &Env, name: &str, bot: &Bot, agent: &str, first: bool, dry: bool) -> Result<String> {
    let home = env.agent_dir(agent);
    let mut out = format!("\n== {name} (Hermes agent '{agent}')\n");
    let cron: &[CronJob] = if first { &bot.cron } else { &[] };
    let description = if first {
        bot.description.clone()
    } else {
        format!("{} (another instance of {name})", bot.description)
    };

    if !home.exists() {
        let create = [
            &env.hermes_bin,
            "profile",
            "create",
            agent,
            "--description",
            &description,
        ]
        .map(String::from);
        run(&create, dry, &mut out)?;
        if dry {
            out.push_str("  (agent doesn't exist yet: SOUL.md, config.yaml and cron follow once it's created)\n");
            for job in cron {
                out.push_str(&format!("  would add paused cron job: {} {}\n", job.name, job.schedule));
            }
            return Ok(out);
        }
    }

    let soul = soul_text(env, name, bot, agent)?;
    let soul_dst = home.join("SOUL.md");
    if std::fs::read_to_string(&soul_dst).ok().as_deref() != Some(soul.as_str()) {
        out.push_str(&format!("  SOUL.md -> {}\n", soul_dst.display()));
        if !dry {
            backup(&soul_dst)?;
            std::fs::write(&soul_dst, &soul)?;
        }
    }

    let cfg_path = home.join("config.yaml");
    let current = read_yaml(&cfg_path)?;
    let (want, used) = desired_config(env, name, &current)?;
    out.push_str(&format!("  config layers: {}\n", used.join(", ")));
    let missing: Vec<&str> = env
        .layers(name)
        .into_iter()
        .filter(|(n, p)| ["sandbox", "mcp"].contains(n) && !p.exists())
        .map(|(n, _)| n)
        .collect();
    if !missing.is_empty() {
        out.push_str(&format!("  not rendered yet (skipped): {}\n", missing.join(", ")));
    }
    if want != current {
        let (now, after) = (dump(&current)?, dump(&want)?);
        let diff = similar::TextDiff::from_lines(&now, &after);
        for line in diff
            .unified_diff()
            .context_radius(1)
            .header("config.yaml (now)", "config.yaml (after)")
            .to_string()
            .lines()
        {
            out.push_str(&format!("    {line}\n"));
        }
        if !dry {
            backup(&cfg_path)?;
            std::fs::write(&cfg_path, format!("{MANAGED_HEADER}{after}"))?;
        }
    } else {
        out.push_str("  config.yaml already up to date\n");
    }

    let have = env.existing_job_names(agent);
    for job in cron {
        if have.contains(&job.name) {
            out.push_str(&format!("  cron job {} already exists (left as is)\n", job.name));
        } else {
            run(&env.cron_create_cmd(agent, job), dry, &mut out)?;
        }
    }
    Ok(out)
}
