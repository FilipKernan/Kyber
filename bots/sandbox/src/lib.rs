//! Renders each bot's Hermes `terminal:` block from `sandboxes.toml`.
//!
//! Keys under `[defaults]` and `[bots.<name>]` pass through to Hermes as they are,
//! except two Kyber shortcuts: `gpu = true` adds `--gpus=all`, and `mounts` turns
//! `path-key:container-path[:ro|rw]` into a `docker_volumes` entry.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use toml::{Table, Value};

/// Kyber's own keys; never passed to Hermes.
const KYBER_KEYS: [&str; 2] = ["gpu", "mounts"];
/// List keys that are rebuilt rather than copied.
const LIST_KEYS: [&str; 3] = ["docker_volumes", "docker_extra_args", "docker_forward_env"];
/// docker run flags that would undo Hermes' hardening.
const UNSAFE_ARGS: [&str; 6] = [
    "--privileged",
    "--cap-add",
    "--user",
    "--network",
    "--pid",
    "--ipc=host",
];

/// The parsed `sandboxes.toml`.
#[derive(Debug, Clone)]
pub struct Config {
    pub paths: Table,
    pub defaults: Table,
    pub bots: Table,
}

/// A bot's resolved `terminal:` block, keys in the order Hermes will see them.
pub type Terminal = Vec<(String, Value)>;

pub fn load(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&text).with_context(|| format!("in {}", path.display()))
}

pub fn parse(text: &str) -> Result<Config> {
    let mut root: Table = text.parse()?;
    if let Some(key) = root
        .keys()
        .find(|k| !["paths", "defaults", "bots"].contains(&k.as_str()))
    {
        bail!("unknown top-level key '{key}' (expected paths, defaults, bots)");
    }
    let mut take = |key: &str| -> Result<Table> {
        match root.remove(key) {
            None => Ok(Table::new()),
            Some(Value::Table(t)) => Ok(t),
            Some(_) => bail!("'{key}' must be a table"),
        }
    };
    let cfg = Config {
        paths: take("paths")?,
        defaults: take("defaults")?,
        bots: take("bots")?,
    };
    if let Some(key) = cfg.paths.iter().find(|(_, v)| !v.is_str()).map(|(k, _)| k) {
        bail!("paths.{key} must be a string");
    }
    if let Some(bot) = cfg.bots.iter().find(|(_, v)| !v.is_table()).map(|(k, _)| k) {
        bail!("bots.{bot} must be a table");
    }
    Ok(cfg)
}

/// `~` expanded, made absolute and normalized, like Python's abspath(expanduser(p)).
pub fn expand(p: &str) -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let raw = if p == "~" {
        home
    } else if let Some(rest) = p.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(p)
    };
    let abs = if raw.is_absolute() {
        raw
    } else {
        std::env::current_dir().unwrap_or_default().join(raw)
    };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn strings(bot: &str, key: &str, v: Option<&Value>) -> Result<Vec<String>> {
    let Some(v) = v else { return Ok(vec![]) };
    let err = || anyhow!("{bot}: {key} must be a list of strings");
    v.as_array()
        .ok_or_else(err)?
        .iter()
        .map(|x| x.as_str().map(str::to_owned).ok_or_else(err))
        .collect()
}

/// Merges `[defaults]` with the bot's table and turns Kyber shortcuts into Hermes keys.
pub fn resolve(cfg: &Config, bot: &str) -> Result<Terminal> {
    let own = cfg
        .bots
        .get(bot)
        .and_then(Value::as_table)
        .ok_or_else(|| anyhow!("no bot '{bot}' in sandboxes.toml"))?;
    // A bot's key overrides the default in place, so defaults keep their order.
    let mut spec = cfg.defaults.clone();
    for (k, v) in own {
        spec.insert(k.clone(), v.clone());
    }

    let mut volumes = strings(bot, "docker_volumes", spec.get("docker_volumes"))?;
    for m in strings(bot, "mounts", spec.get("mounts"))? {
        let Some((key, rest)) = m.split_once(':') else {
            bail!("{bot}: mount '{m}' must be path-key:container-path[:ro]");
        };
        let host = cfg
            .paths
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("{bot}: mount '{m}' uses unknown path '{key}'"))?;
        let (target, mode) = rest.split_once(':').unwrap_or((rest, ""));
        if !target.starts_with('/') {
            bail!("{bot}: container path in '{m}' must be absolute");
        }
        if !["", "ro", "rw"].contains(&mode) {
            bail!("{bot}: mount mode in '{m}' must be ro or rw");
        }
        let mut vol = format!("{}:{target}", expand(host).display());
        if !mode.is_empty() {
            vol.push(':');
            vol.push_str(mode);
        }
        volumes.push(vol);
    }

    let mut extra = strings(bot, "docker_extra_args", spec.get("docker_extra_args"))?;
    match spec.get("gpu") {
        None | Some(Value::Boolean(false)) => {}
        Some(Value::Boolean(true)) => extra.push("--gpus=all".into()),
        Some(_) => bail!("{bot}: gpu must be true or false"),
    }
    let bad: Vec<&String> = extra
        .iter()
        .filter(|a| UNSAFE_ARGS.iter().any(|u| a.starts_with(u)))
        .collect();
    if !bad.is_empty() {
        bail!("{bot}: {bad:?} would weaken the sandbox; use docker_network for networking");
    }
    let forward = strings(bot, "docker_forward_env", spec.get("docker_forward_env"))?;

    let mut out: Terminal = spec
        .into_iter()
        .filter(|(k, _)| !KYBER_KEYS.contains(&k.as_str()) && !LIST_KEYS.contains(&k.as_str()))
        .collect();
    let list = |xs: Vec<String>| Value::Array(xs.into_iter().map(Value::String).collect());
    for (key, xs) in [
        ("docker_volumes", volumes),
        ("docker_extra_args", extra),
        ("docker_forward_env", forward),
    ] {
        if !xs.is_empty() {
            out.push((key.into(), list(xs)));
        }
    }
    Ok(out)
}

fn to_json(v: &Value) -> Result<serde_json::Value> {
    Ok(match v {
        Value::String(s) => s.clone().into(),
        Value::Integer(i) => (*i).into(),
        Value::Float(f) => serde_json::Number::from_f64(*f)
            .ok_or_else(|| anyhow!("{f} isn't a finite number"))?
            .into(),
        Value::Boolean(b) => (*b).into(),
        Value::Datetime(d) => d.to_string().into(),
        Value::Array(a) => serde_json::Value::Array(a.iter().map(to_json).collect::<Result<_>>()?),
        Value::Table(t) => serde_json::Value::Object(
            t.iter()
                .map(|(k, v)| Ok((k.clone(), to_json(v)?)))
                .collect::<Result<_>>()?,
        ),
    })
}

/// JSON with a space after each comma between items, as Python's json.dumps writes it.
fn flow(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Array(a) => format!("[{}]", a.iter().map(flow).collect::<Vec<_>>().join(", ")),
        serde_json::Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", serde_json::Value::from(k.as_str()), flow(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => other.to_string(),
    }
}

/// The `terminal:` block as YAML. Each value is written as JSON, which YAML reads as a flow value.
pub fn to_yaml(bot: &str, terminal: &Terminal) -> Result<String> {
    let mut s = format!("# {bot} sandbox. Generated by kyber-sandbox; edit sandboxes.toml instead.\nterminal:\n");
    for (k, v) in terminal {
        s.push_str(&format!("  {k}: {}\n", flow(&to_json(v)?)));
    }
    Ok(s)
}

/// Host folders that some bot mounts, sorted by path key.
pub fn host_dirs(cfg: &Config) -> Vec<PathBuf> {
    let mut keys: Vec<&str> = cfg
        .bots
        .values()
        .filter_map(|b| b.get("mounts").and_then(Value::as_array))
        .flatten()
        .filter_map(|m| m.as_str().and_then(|s| s.split(':').next()))
        .filter(|k| cfg.paths.contains_key(*k))
        .collect();
    keys.sort();
    keys.dedup();
    keys.iter()
        .filter_map(|k| cfg.paths.get(*k).and_then(Value::as_str))
        .map(expand)
        .collect()
}
