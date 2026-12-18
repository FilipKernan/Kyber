//! Renders each bot's Hermes `terminal:` block from `sandboxes.toml`.
//!
//! Keys under `[defaults]` and `[bots.<name>]` pass through to Hermes, except Kyber's own:
//! `gpu` adds `--gpus=...`, `mounts` turns `path-key:container-path[:ro|rw]` into a
//! `docker_volumes` entry, and `pids_limit` caps processes.
//!
//! Everything is checked before anything is written. The checks are about one bot escaping
//! its container and about one bot reaching another: an allowlist for `docker run` flags,
//! no raw volumes, no sensitive host folders, read-only unless a mount says `rw`, at most
//! one bot writing to any host folder, no secrets forwarded, and resource caps on every bot.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use toml::{Table, Value};

/// Kyber's own keys; never passed to Hermes.
const KYBER_KEYS: [&str; 3] = ["gpu", "mounts", "pids_limit"];
/// List keys that are rebuilt rather than copied.
const LIST_KEYS: [&str; 3] = ["docker_volumes", "docker_extra_args", "docker_forward_env"];
/// Hermes `terminal.*` keys that may pass through. Anything else is refused, so a typo or a
/// key that changes the backend can't slip past. Add a key here only after reading what it does.
const HERMES_KEYS: [&str; 10] = [
    "backend",
    "docker_image",
    "docker_network",
    "container_cpu",
    "container_memory",
    "container_persistent",
    "docker_persist_across_processes",
    "docker_mount_cwd_to_workspace",
    "docker_extra_args",
    "docker_forward_env",
];
/// The only `docker run` flags a bot may add, each as one `--flag=value` token, so a value
/// can't hide in the next item. Everything else (volumes, devices, security options,
/// namespaces, capabilities, other containers' volumes or networks) is refused.
const ALLOWED_ARGS: [&str; 1] = ["--shm-size="];
/// Default process cap per container, so a fork bomb in one bot can't starve the others.
pub const DEFAULT_PIDS_LIMIT: i64 = 512;
/// Environment variable names that look like secrets; never forwarded into a container.
const SECRET_WORDS: [&str; 9] = [
    "KEY",
    "TOKEN",
    "SECRET",
    "PASS",
    "CREDENTIAL",
    "AUTH",
    "COOKIE",
    "SESSION",
    "PRIVATE",
];
/// Host folders no bot may mount, relative to $HOME, nor any folder that contains one.
/// `.hermes` holds every agent's config and SOUL.md: mounting it lets one bot rewrite another.
const SENSITIVE_HOME: [&str; 10] = [
    ".ssh",
    ".gnupg",
    ".config",
    ".hermes",
    ".pi",
    ".docker",
    ".kube",
    ".aws",
    ".local/share/keyrings",
    ".netrc",
];
/// Absolute host paths no bot may mount, nor any folder that contains one.
const SENSITIVE_ABS: [&str; 10] = [
    "/etc",
    "/proc",
    "/sys",
    "/dev",
    "/boot",
    "/root",
    "/run",
    "/var/run",
    "/var/lib/docker",
    "/usr",
];
/// Container paths a mount may not cover: system folders, and the folders Hermes persists.
const PROTECTED_TARGETS: [&str; 12] = [
    "/",
    "/bin",
    "/sbin",
    "/usr",
    "/lib",
    "/lib64",
    "/etc",
    "/proc",
    "/sys",
    "/dev",
    "/root",
    "/workspace",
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

/// One bot's mount after checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Mount {
    pub key: String,
    pub host: PathBuf,
    pub target: String,
    pub writable: bool,
}

fn is_within(path: &Path, dir: &Path) -> bool {
    path.starts_with(dir)
}

/// Refuses a host folder that is, contains or sits inside something no bot should see.
fn check_host(bot: &str, key: &str, host: &Path) -> Result<()> {
    let home = expand("~");
    if host == Path::new("/") || host == home || is_within(&home, host) {
        bail!(
            "{bot}: path '{key}' ({}) would expose your whole home folder or more",
            host.display()
        );
    }
    let sensitive = SENSITIVE_HOME
        .iter()
        .map(|p| home.join(p))
        // When $HOME is /root (a root login), the home-folder rules above cover it instead.
        .chain(SENSITIVE_ABS.iter().map(PathBuf::from).filter(|s| !home.starts_with(s)))
        .chain([PathBuf::from("/var/run/docker.sock"), PathBuf::from("/run/docker.sock")]);
    for s in sensitive {
        if is_within(host, &s) || is_within(&s, host) {
            bail!(
                "{bot}: path '{key}' ({}) overlaps {}, which no bot may mount",
                host.display(),
                s.display()
            );
        }
    }
    if host.components().any(|c| c.as_os_str() == "docker.sock") {
        bail!("{bot}: path '{key}' is a Docker socket");
    }
    Ok(())
}

/// Resolves symlinks where the folder already exists, so a link can't point a mount somewhere else.
fn real_path(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn check_target(bot: &str, m: &str, target: &str) -> Result<()> {
    if !target.starts_with('/') {
        bail!("{bot}: container path in '{m}' must be absolute");
    }
    if target.split('/').any(|c| c == ".." || c == ".") {
        bail!("{bot}: container path in '{m}' can't use . or ..");
    }
    let t = target.trim_end_matches('/');
    let t = if t.is_empty() { "/" } else { t };
    if PROTECTED_TARGETS.contains(&t) {
        bail!("{bot}: mount '{m}' would cover {t} in the container");
    }
    if ["/proc", "/sys", "/dev", "/etc"]
        .iter()
        .any(|p| Path::new(t).starts_with(p))
    {
        bail!("{bot}: mount '{m}' goes inside a system folder");
    }
    Ok(())
}

/// The bot's mounts, checked one by one. Read-only unless the mount says `:rw`.
pub fn mounts(cfg: &Config, bot: &str, spec: &Table) -> Result<Vec<Mount>> {
    let mut out = vec![];
    for m in strings(bot, "mounts", spec.get("mounts"))? {
        let Some((key, rest)) = m.split_once(':') else {
            bail!("{bot}: mount '{m}' must be path-key:container-path[:ro|rw]");
        };
        let host = cfg
            .paths
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("{bot}: mount '{m}' uses unknown path '{key}'"))?;
        let (target, mode) = rest.split_once(':').unwrap_or((rest, "ro"));
        if !["ro", "rw"].contains(&mode) {
            bail!("{bot}: mount mode in '{m}' must be ro or rw");
        }
        check_target(bot, &m, target)?;
        let host = real_path(&expand(host));
        check_host(bot, key, &host)?;
        out.push(Mount {
            key: key.into(),
            host,
            target: target.into(),
            writable: mode == "rw",
        });
    }
    Ok(out)
}

fn spec_of(cfg: &Config, bot: &str) -> Result<Table> {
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
    Ok(spec)
}

fn positive(bot: &str, spec: &Table, key: &str) -> Result<i64> {
    match spec.get(key) {
        Some(Value::Integer(n)) if *n > 0 => Ok(*n),
        Some(Value::Float(f)) if *f > 0.0 => Ok(f.ceil() as i64),
        None => bail!("{bot}: {key} must be set, so one bot can't take the whole machine"),
        Some(_) => bail!("{bot}: {key} must be a positive number"),
    }
}

/// Merges `[defaults]` with the bot's table, checks it, and turns Kyber keys into Hermes keys.
pub fn resolve(cfg: &Config, bot: &str) -> Result<Terminal> {
    let spec = spec_of(cfg, bot)?;
    if let Some(k) = spec
        .keys()
        .find(|k| !HERMES_KEYS.contains(&k.as_str()) && !KYBER_KEYS.contains(&k.as_str()))
    {
        bail!(
            "{bot}: unknown key '{k}' (allowed: {}, {})",
            HERMES_KEYS.join(", "),
            KYBER_KEYS.join(", ")
        );
    }
    if spec.get("backend").and_then(Value::as_str) != Some("docker") {
        bail!("{bot}: backend must be \"docker\"; any other backend runs commands outside a container");
    }
    if spec.get("docker_mount_cwd_to_workspace") == Some(&Value::Boolean(true)) {
        bail!("{bot}: docker_mount_cwd_to_workspace would mount whatever folder Hermes starts in; use mounts");
    }
    if spec
        .get("docker_image")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        bail!("{bot}: docker_image must be set");
    }
    positive(bot, &spec, "container_cpu")?;
    positive(bot, &spec, "container_memory")?;
    if spec.contains_key("docker_volumes") {
        bail!("{bot}: use mounts with a [paths] key instead of docker_volumes, so every host folder is checked");
    }

    let volumes: Vec<String> = mounts(cfg, bot, &spec)?
        .iter()
        .map(|m| {
            format!(
                "{}:{}:{}",
                m.host.display(),
                m.target,
                if m.writable { "rw" } else { "ro" }
            )
        })
        .collect();

    let extra = strings(bot, "docker_extra_args", spec.get("docker_extra_args"))?;
    let bad: Vec<&String> = extra
        .iter()
        .filter(|a| !ALLOWED_ARGS.iter().any(|ok| a.starts_with(ok) && a.len() > ok.len()))
        .collect();
    if !bad.is_empty() {
        bail!(
            "{bot}: {bad:?} isn't allowed; docker_extra_args takes only {} as one --flag=value item each \
             (networking is docker_network, folders are mounts, GPUs are gpu)",
            ALLOWED_ARGS.join(" ")
        );
    }
    let mut extra = extra;
    match spec.get("gpu") {
        None | Some(Value::Boolean(false)) => {}
        Some(Value::Boolean(true)) => extra.push("--gpus=all".into()),
        Some(Value::Integer(n)) if *n >= 0 => extra.push(format!("--gpus=device={n}")),
        Some(_) => bail!("{bot}: gpu must be true, false or a GPU index"),
    }
    let pids = match spec.get("pids_limit") {
        None => DEFAULT_PIDS_LIMIT,
        Some(Value::Integer(n)) if (16..=65536).contains(n) => *n,
        Some(_) => bail!("{bot}: pids_limit must be a whole number from 16 to 65536"),
    };
    extra.push(format!("--pids-limit={pids}"));

    let forward = strings(bot, "docker_forward_env", spec.get("docker_forward_env"))?;
    for name in &forward {
        let up = name.to_uppercase();
        if SECRET_WORDS.iter().any(|w| up.contains(w)) {
            bail!("{bot}: '{name}' looks like a secret; containers run model-written commands, so it isn't forwarded");
        }
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            bail!("{bot}: '{name}' isn't a plain environment variable name");
        }
    }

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

/// Checks across bots: no host folder that one bot can write may be mounted by any other bot,
/// read-only or not, and nested folders count as the same folder. Otherwise one bot could plant
/// files (or instructions) that another bot reads or runs.
pub fn check_shared(cfg: &Config) -> Result<()> {
    let mut all: Vec<(String, Mount)> = vec![];
    for bot in cfg.bots.keys() {
        for m in mounts(cfg, bot, &spec_of(cfg, bot)?)? {
            all.push((bot.clone(), m));
        }
    }
    for (i, (a, ma)) in all.iter().enumerate() {
        for (b, mb) in &all[i + 1..] {
            let overlap = is_within(&ma.host, &mb.host) || is_within(&mb.host, &ma.host);
            if a != b && overlap && (ma.writable || mb.writable) {
                bail!(
                    "{a} and {b} share {} ('{}' / '{}') and at least one can write it; \
                     give each bot its own folder, or make both read-only",
                    if ma.host.starts_with(&mb.host) {
                        mb.host.display()
                    } else {
                        ma.host.display()
                    },
                    ma.key,
                    mb.key
                );
            }
        }
    }
    Ok(())
}

/// Checks every bot, one by one and then together. Run this before writing anything.
pub fn check_all(cfg: &Config) -> Result<Vec<(String, Terminal)>> {
    let blocks = cfg
        .bots
        .keys()
        .map(|b| Ok((b.clone(), resolve(cfg, b)?)))
        .collect::<Result<Vec<_>>>()?;
    check_shared(cfg)?;
    Ok(blocks)
}

/// Things that are allowed but worth a look: unpinned images and bots with network access.
pub fn warnings(cfg: &Config) -> Vec<String> {
    let mut by_image: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut out = vec![];
    for bot in cfg.bots.keys() {
        let Ok(spec) = spec_of(cfg, bot) else { continue };
        if let Some(img) = spec.get("docker_image").and_then(Value::as_str)
            && !img.contains("@sha256:")
        {
            by_image.entry(img.to_string()).or_default().push(bot.clone());
        }
        if spec.get("docker_network") == Some(&Value::Boolean(true)) {
            out.push(format!(
                "{bot} has network access; keep host services on 127.0.0.1 and inter-container traffic off (see README)"
            ));
        }
    }
    for (img, bots) in by_image {
        out.push(format!(
            "{img} isn't pinned by digest (used by {}); pin it once it works",
            bots.join(", ")
        ));
    }
    out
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
