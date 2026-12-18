//! Routing log for the Laya router (build step 7 scaffold).
//!
//! Until a router exists, you route by hand: you DM a bot or @mention it in #kyber. Each of
//! those messages is a labelled example ("this text went to scout"). This crate collects them,
//! lets a plain prompt-based router guess on the same messages, and exports the training set.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, SecondsFormat, Utc};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

/// The step 1 test agent isn't a routing target.
pub const SKIP_BOTS: &[&str] = &["lab"];
pub const SCHEMA: u32 = 1;

/// Where things live. Every field comes from an environment variable, with the defaults below.
#[derive(Clone, Debug)]
pub struct Config {
    /// `KYBER_ROUTING_DIR`, default `~/kyber/routing`
    pub dir: PathBuf,
    /// `KYBER_BOTS_TOML`, default `bots/profiles/bots.toml` in this checkout
    pub bots_toml: PathBuf,
    /// `KYBER_MATRIX_SECRETS`, default `~/.config/kyber/matrix`
    pub matrix_secrets: PathBuf,
    /// `KYBER_SYNAPSE_LOCAL`, default `http://127.0.0.1:8008`
    pub synapse: String,
    /// `KYBER_LLM_URL`, default `http://127.0.0.1:8080/v1`
    pub llm_url: String,
    /// `KYBER_LLM_MODEL`, empty means whatever the server serves
    pub llm_model: String,
    /// `KYBER_ROUTING_MIN_PER_BOT`, default 30
    pub min_per_bot: usize,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None if p == "~" => home(),
        None => PathBuf::from(p),
    }
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let min = var("KYBER_ROUTING_MIN_PER_BOT").unwrap_or_else(|| "30".into());
        Ok(Config {
            dir: var("KYBER_ROUTING_DIR")
                .map(|p| expand(&p))
                .unwrap_or_else(|| home().join("kyber/routing")),
            bots_toml: var("KYBER_BOTS_TOML")
                .map(|p| expand(&p))
                .unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../bots/profiles/bots.toml"))),
            matrix_secrets: expand(&var("KYBER_MATRIX_SECRETS").unwrap_or_else(|| "~/.config/kyber/matrix".into())),
            synapse: var("KYBER_SYNAPSE_LOCAL").unwrap_or_else(|| "http://127.0.0.1:8008".into()),
            llm_url: var("KYBER_LLM_URL").unwrap_or_else(|| "http://127.0.0.1:8080/v1".into()),
            llm_model: var("KYBER_LLM_MODEL").unwrap_or_default(),
            min_per_bot: min
                .parse()
                .with_context(|| format!("KYBER_ROUTING_MIN_PER_BOT={min} isn't a number"))?,
        })
    }

    pub fn log(&self) -> PathBuf {
        self.dir.join("decisions.jsonl")
    }
}

/// Bot name to description, sorted by name.
pub type Bots = BTreeMap<String, String>;

/// One logged message.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Record {
    pub schema: u32,
    /// Matrix event id, or `manual-<hash>` / `router-<hash>`
    pub id: String,
    /// When the message was sent, ISO UTC
    pub ts: String,
    /// `matrix-dm` | `matrix-mention` | `manual` | `router`
    pub source: String,
    /// The message, mentions stripped
    pub text: String,
    /// Your pick (the label), or None for a router-only guess
    pub bot: Option<String>,
    /// Did it need the heavy model? None until you label it
    pub heavy: Option<bool>,
    /// The baseline router's guess, if it made one
    pub router: Option<Guess>,
    /// Hash of the bot descriptions the example was routed against
    pub catalog: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Guess {
    pub bot: Option<String>,
    pub heavy: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

// ----------------------------------------------------------------------------- bots + log

pub fn load_bots(path: &Path) -> Result<Bots> {
    if !path.exists() {
        bail!(
            "no bot list at {} (set KYBER_BOTS_TOML; it comes with the step 5 PR)",
            path.display()
        );
    }
    let doc: toml::Table = toml::from_str(&fs::read_to_string(path)?).with_context(|| path.display().to_string())?;
    let bots = doc
        .get("bots")
        .and_then(|b| b.as_table())
        .ok_or_else(|| anyhow!("{}: no [bots]", path.display()))?;
    let mut out = Bots::new();
    for (name, b) in bots {
        if SKIP_BOTS.contains(&name.as_str()) {
            continue;
        }
        let desc = b.get("description").and_then(|d| d.as_str());
        let desc = desc.ok_or_else(|| anyhow!("{}: bots.{name} has no description", path.display()))?;
        out.insert(name.clone(), desc.to_string());
    }
    Ok(out)
}

fn sha1_hex(s: &str) -> String {
    Sha1::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn catalog_hash(bots: &Bots) -> String {
    sha1_hex(&serde_json::to_string(bots).expect("map of strings"))[..10].to_string()
}

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, false)
}

pub fn read_log(cfg: &Config) -> Result<Vec<Record>> {
    let log = cfg.log();
    if !log.exists() {
        return Ok(vec![]);
    }
    let text = fs::read_to_string(&log)?;
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| serde_json::from_str(l).with_context(|| format!("{} line {}", log.display(), i + 1)))
        .collect()
}

fn private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| dir.display().to_string())
}

/// Write the whole log atomically, readable only by you.
pub fn write_log(cfg: &Config, rows: &[Record]) -> Result<()> {
    private_dir(&cfg.dir)?;
    let log = cfg.log();
    let tmp = log.with_extension("tmp");
    let mut body = String::new();
    for r in rows {
        body.push_str(&serde_json::to_string(r)?);
        body.push('\n');
    }
    fs::write(&tmp, body)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, &log)?;
    Ok(())
}

pub fn record(
    id: String,
    text: String,
    source: &str,
    bot: Option<String>,
    heavy: Option<bool>,
    catalog: String,
) -> Record {
    Record {
        schema: SCHEMA,
        id,
        ts: now(),
        source: source.into(),
        text,
        bot,
        heavy,
        router: None,
        catalog,
    }
}

pub fn yes_no(v: Option<&str>) -> Option<bool> {
    v.map(|v| matches!(v.to_lowercase().as_str(), "y" | "yes" | "true" | "1"))
}

// ----------------------------------------------------------------------------- the prompt

pub fn system_prompt(bots: &Bots) -> String {
    let lines: Vec<String> = bots.iter().map(|(name, desc)| format!("- {name}: {desc}")).collect();
    format!(
        "You route Filip's messages to one of his bots. Pick the bot whose description fits best.\n\
         Also say whether answering needs the heavy model (long multi-step reasoning, design, \
         or large documents) so it can be preloaded.\n\n\
         Bots:\n{}\n\n\
         Answer with JSON only: {{\"bot\": \"<name>\", \"heavy\": true|false}}",
        lines.join("\n")
    )
}

static JSON_OBJECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\{.*\}").unwrap());

/// Pull `{"bot", "heavy"}` out of the model's answer. Anything unknown or malformed becomes None.
pub fn parse_answer(text: &str, bots: &Bots) -> Guess {
    let ans: Value = JSON_OBJECT
        .find(text)
        .and_then(|m| serde_json::from_str(m.as_str()).ok())
        .unwrap_or(Value::Null);
    let bot = ans
        .get("bot")
        .and_then(|b| b.as_str())
        .filter(|b| bots.contains_key(*b))
        .map(String::from);
    let heavy = ans.get("heavy").and_then(|h| h.as_bool());
    Guess {
        bot,
        heavy,
        model: None,
    }
}

const QUOTE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'/');

fn quote(s: &str) -> String {
    utf8_percent_encode(s, QUOTE).to_string()
}

fn agent(timeout: u64) -> ureq::Agent {
    // Synapse and the model server are both on the rig, so no proxy from the environment.
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout)))
        .proxy(None)
        .build()
        .into()
}

pub fn chat(cfg: &Config, messages: Value) -> Result<(String, String)> {
    let mut body = json!({"messages": messages, "temperature": 0, "max_tokens": 60});
    if !cfg.llm_model.is_empty() {
        body["model"] = json!(cfg.llm_model);
    }
    let url = format!("{}/chat/completions", cfg.llm_url.trim_end_matches('/'));
    let res: Value = agent(120)
        .post(&url)
        .send_json(&body)
        .and_then(|mut r| r.body_mut().read_json())
        .map_err(|e| anyhow!("local model at {} didn't answer: {e}", cfg.llm_url))?;
    let content = res["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let model = res
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or(&cfg.llm_model)
        .to_string();
    Ok((content, model))
}

pub fn baseline(cfg: &Config, text: &str, bots: &Bots) -> Result<Guess> {
    let msgs = json!([{"role": "system", "content": system_prompt(bots)}, {"role": "user", "content": text}]);
    let (content, model) = chat(cfg, msgs)?;
    Ok(Guess {
        model: Some(model),
        ..parse_answer(&content, bots)
    })
}

// ----------------------------------------------------------------------------- Matrix harvest

fn matrix(cfg: &Config, path: &str, token: &str) -> Result<Value> {
    let url = format!("{}{path}", cfg.synapse);
    agent(30)
        .get(&url)
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .and_then(|mut r| r.body_mut().read_json())
        .map_err(|e| anyhow!("Synapse at {}: {e}", cfg.synapse))
}

static MXID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@[\w.=/-]+:[\w.-]+(:\d+)?:?\s*").unwrap());

/// Label one of your messages: `(bot, source, cleaned text)`, with bot None if it isn't a clean label.
/// `bot_ids` maps Matrix user ids to bot names.
pub fn label_message(
    body: &str,
    mentions: &[String],
    members: &HashSet<String>,
    me: &str,
    bot_ids: &HashMap<String, String>,
) -> (Option<String>, &'static str, String) {
    let others: Vec<&String> = members
        .iter()
        .filter(|m| m.as_str() != me)
        .filter_map(|m| bot_ids.get(m))
        .collect();
    let mut named: Vec<&String> = mentions.iter().filter_map(|m| bot_ids.get(m)).collect();
    if named.is_empty() {
        // older clients put mentions only in the body
        named = bot_ids
            .iter()
            .filter(|(uid, b)| {
                body.contains(uid.as_str())
                    || Regex::new(&format!(r"(?:^|[^\w])@?{}:", regex::escape(b)))
                        .unwrap()
                        .is_match(body)
            })
            .map(|(_, b)| b)
            .collect();
    }
    let clean = MXID.replace_all(body, "");
    let names: Vec<String> = bot_ids.values().map(|b| regex::escape(b)).collect();
    let lead = Regex::new(&format!(r"^\s*({})\s*:\s*", names.join("|"))).unwrap();
    let clean = lead.replace(&clean, "").trim().to_string();
    if members.len() == 2 && others.len() == 1 {
        return (Some(others[0].clone()), "matrix-dm", clean);
    }
    let unique: HashSet<&String> = named.into_iter().collect();
    if unique.len() == 1 {
        return (unique.into_iter().next().cloned(), "matrix-mention", clean);
    }
    (None, "", clean) // no bot, or several
}

/// Pull your messages to bots from every joined room into the log. Returns (added, skipped).
pub fn harvest(cfg: &Config, bots: &Bots) -> Result<(usize, usize)> {
    let acct = cfg.matrix_secrets.join("filip.json");
    if !acct.exists() {
        bail!(
            "no {}; run gateway/kyber_matrix.py accounts first (step 2)",
            acct.display()
        );
    }
    let me_acct: Value = serde_json::from_str(&fs::read_to_string(&acct)?)?;
    let token = me_acct["access_token"]
        .as_str()
        .ok_or_else(|| anyhow!("{}: no access_token", acct.display()))?;
    let me = me_acct["user_id"]
        .as_str()
        .ok_or_else(|| anyhow!("{}: no user_id", acct.display()))?;
    let server = me
        .split_once(':')
        .map(|(_, s)| s)
        .ok_or_else(|| anyhow!("odd user id {me}"))?;
    let bot_ids: HashMap<String, String> = bots.keys().map(|b| (format!("@{b}:{server}"), b.clone())).collect();
    let mut rows = read_log(cfg)?;
    let mut seen: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
    let cat = catalog_hash(bots);
    let (mut added, mut skipped) = (0, 0);
    let filt = quote(&json!({"types": ["m.room.message"], "senders": [me]}).to_string());

    let rooms = matrix(cfg, "/_matrix/client/v3/joined_rooms", token)?;
    for room in rooms["joined_rooms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str())
    {
        let q = quote(room);
        let joined = matrix(cfg, &format!("/_matrix/client/v3/rooms/{q}/joined_members"), token)?;
        let members: HashSet<String> = joined["joined"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| k.clone())
            .collect();
        if !members.iter().any(|m| bot_ids.contains_key(m)) {
            continue;
        }
        let mut from = String::new();
        loop {
            let path = format!("/_matrix/client/v3/rooms/{q}/messages?dir=b&limit=100&filter={filt}{from}");
            let page = matrix(cfg, &path, token)?;
            let chunk = page["chunk"].as_array().cloned().unwrap_or_default();
            for ev in &chunk {
                let id = ev["event_id"].as_str().unwrap_or_default();
                let c = &ev["content"];
                let is_edit = c["m.relates_to"]["rel_type"] == "m.replace";
                if seen.contains(id) || c["msgtype"] != "m.text" || is_edit {
                    continue;
                }
                let mentions: Vec<String> = c["m.mentions"]["user_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect();
                let body = c["body"].as_str().unwrap_or_default();
                let (bot, source, text) = label_message(body, &mentions, &members, me, &bot_ids);
                let Some(bot) = bot.filter(|_| !text.is_empty()) else {
                    skipped += 1;
                    continue;
                };
                let ms = ev["origin_server_ts"].as_i64().unwrap_or_default();
                let ts = DateTime::<Utc>::from_timestamp_millis(ms)
                    .unwrap_or_default()
                    .to_rfc3339_opts(SecondsFormat::Secs, false);
                rows.push(Record {
                    ts,
                    ..record(id.into(), text, source, Some(bot), None, cat.clone())
                });
                seen.insert(id.into());
                added += 1;
            }
            match page["end"].as_str() {
                Some(end) if !chunk.is_empty() => from = format!("&from={}", quote(end)),
                _ => break,
            }
        }
    }
    rows.sort_by(|a, b| a.ts.cmp(&b.ts));
    write_log(cfg, &rows)?;
    Ok((added, skipped))
}

// ----------------------------------------------------------------------------- export + stats

/// "train" or "eval", from a hash of the id, so it doesn't change between exports.
pub fn split_of(id: &str, eval_frac: f64) -> &'static str {
    let h = u32::from_str_radix(&sha1_hex(id)[..8], 16).unwrap() as f64 / u32::MAX as f64;
    if h < eval_frac { "eval" } else { "train" }
}

pub fn to_example(rec: &Record, bots: &Bots) -> Value {
    // Spaced like the format the system prompt asks for.
    let answer = format!(
        r#"{{"bot": {}, "heavy": {}}}"#,
        json!(rec.bot),
        rec.heavy.unwrap_or(false)
    );
    json!({"messages": [
        {"role": "system", "content": system_prompt(bots)},
        {"role": "user", "content": rec.text},
        {"role": "assistant", "content": answer},
    ]})
}

pub fn is_labelled(r: &Record, bots: &Bots) -> bool {
    r.bot.as_ref().is_some_and(|b| bots.contains_key(b)) && !r.text.is_empty()
}

/// Write `train.jsonl` and `eval.jsonl` into `out`. Returns (train, eval, unknown heavy).
pub fn export(
    rows: &[Record],
    bots: &Bots,
    out: &Path,
    eval_frac: f64,
    skip_unknown: bool,
) -> Result<(usize, usize, usize)> {
    private_dir(out)?;
    let data: Vec<&Record> = rows
        .iter()
        .filter(|r| is_labelled(r, bots))
        .filter(|r| !skip_unknown || r.heavy.is_some())
        .collect();
    let (mut train, mut eval) = (String::new(), String::new());
    let (mut nt, mut ne) = (0, 0);
    for r in &data {
        let line = format!("{}\n", to_example(r, bots));
        if split_of(&r.id, eval_frac) == "eval" {
            eval.push_str(&line);
            ne += 1;
        } else {
            train.push_str(&line);
            nt += 1;
        }
    }
    for (name, body) in [("train", train), ("eval", eval)] {
        let path = out.join(format!("{name}.jsonl"));
        let mut f = fs::File::create(&path)?;
        f.write_all(body.as_bytes())?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    }
    Ok((nt, ne, data.iter().filter(|r| r.heavy.is_none()).count()))
}
