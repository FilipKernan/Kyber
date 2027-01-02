//! Pointing Hermes and Pi at the names, and checking that it all works.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use serde_norway::Value as Yaml;

use crate::{NAMES, Roster};

const DEFAULT: &str = NAMES[0];
const PI_PROVIDER: &str = "kyber-local";

pub struct Hermes {
    pub bin: String,
    pub home: PathBuf,
}

impl Hermes {
    fn dir(&self, agent: &str) -> PathBuf {
        if agent == "default" {
            self.home.clone()
        } else {
            self.home.join("profiles").join(agent)
        }
    }

    pub fn exists(&self, agent: &str) -> bool {
        self.dir(agent).is_dir()
    }

    /// (provider, base_url, default model) from the profile's config.yaml; empty if unset.
    fn model(&self, agent: &str) -> Result<(String, String, String)> {
        let path = self.dir(agent).join("config.yaml");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e).with_context(|| path.display().to_string()),
        };
        let cfg: Yaml = serde_norway::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let field = |key| {
            let v = cfg.get("model").and_then(|m| m.get(key)).and_then(Yaml::as_str);
            v.unwrap_or_default().trim_end_matches('/').to_string()
        };
        Ok((field("provider"), field("base_url"), field("default")))
    }

    fn set(&self, agent: &str, key: &str, value: &str) -> Result<()> {
        let out = Command::new(&self.bin)
            .args(["-p", agent, "config", "set", key, value])
            .output()
            .with_context(|| format!("running {}", self.bin))?;
        if !out.status.success() {
            bail!(
                "{} -p {agent} config set {key} failed: {}",
                self.bin,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    /// Point one existing profile at the proxy. A profile that already uses some other
    /// provider or server is left alone unless you named it (`forced`).
    pub fn point(&self, agent: &str, roster: &Roster, url: &str, forced: bool, out: &mut impl Write) -> Result<()> {
        let (provider, base, default) = self.model(agent)?;
        let daily = roster.names[DEFAULT].backend.as_deref().unwrap_or_default();
        let unset = matches!(provider.as_str(), "" | "auto");
        let ours = provider == "custom" && (base == url || base == daily.trim_end_matches('/'));
        if !(forced || unset || ours) {
            writeln!(
                out,
                "  {agent}: left alone, it uses {provider} {base} (to switch: setup --profile {agent})"
            )?;
            return Ok(());
        }
        let keep = NAMES.contains(&default.as_str());
        let mut changes = vec![];
        if provider != "custom" {
            changes.push(("model.provider", "custom"));
        }
        if base != url {
            changes.push(("model.base_url", url));
        }
        if !keep {
            changes.push(("model.default", DEFAULT));
        }
        for (key, value) in &changes {
            self.set(agent, key, value)?;
        }
        let name = if keep { default.as_str() } else { DEFAULT };
        let state = if changes.is_empty() { "already uses" } else { "now uses" };
        writeln!(out, "  {agent}: {state} {name}")?;
        Ok(())
    }

    /// Does an existing profile go through the proxy?
    fn uses(&self, agent: &str, url: &str) -> bool {
        self.model(agent)
            .is_ok_and(|(_, base, default)| base == url && NAMES.contains(&default.as_str()))
    }
}

/// Add or update the `kyber-local` provider in Pi's models.json; other providers are kept.
pub fn point_pi(agent_dir: &Path, roster: &Roster, url: &str, out: &mut impl Write) -> Result<()> {
    let path = agent_dir.join("models.json");
    let old = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| path.display().to_string()),
    };
    let mut doc: Value = serde_json::from_str(old.as_deref().unwrap_or("{}")).with_context(|| {
        format!(
            "{} isn't plain JSON; add the {PI_PROVIDER} provider by hand",
            path.display()
        )
    })?;
    let before = doc.clone();
    let models: Vec<Value> = NAMES
        .iter()
        .map(|&name| {
            // Names without an engine yet get daily's window, so Pi doesn't assume its 128K default.
            let context = roster.names[name].context.or(roster.names[DEFAULT].context);
            let mut m = json!({"id": name});
            if let Some(context) = context {
                m["contextWindow"] = json!(context);
            }
            m
        })
        .collect();
    let provider = doc
        .as_object_mut()
        .map(|d| d.entry("providers").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
        .map(|p| p.entry(PI_PROVIDER).or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| anyhow!("{}: unexpected shape", path.display()))?;
    provider.insert("baseUrl".into(), json!(url));
    provider.insert("api".into(), json!("openai-completions"));
    provider.insert("apiKey".into(), json!("local"));
    provider.insert("models".into(), Value::Array(models));
    if doc == before {
        writeln!(out, "  Pi: already uses the names")?;
        return Ok(());
    }
    fs::create_dir_all(agent_dir)?;
    if let Some(old) = old {
        fs::write(agent_dir.join("models.json.bak"), old)?;
    }
    fs::write(&path, serde_json::to_string_pretty(&doc)? + "\n")?;
    writeln!(out, "  Pi: {} has the names under {PI_PROVIDER}", path.display())?;
    Ok(())
}

fn agent(timeout: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout)))
        .http_status_as_error(false)
        .proxy(None)
        .build()
        .into()
}

fn get(url: &str) -> Result<Value> {
    Ok(agent(10).get(url).call()?.body_mut().read_json()?)
}

pub fn listed_names(url: &str) -> Result<Vec<String>> {
    let models = get(&format!("{url}/models"))?;
    let data = models["data"].as_array().context("no model list")?;
    Ok(data.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
}

fn ask(url: &str, name: &str) -> Result<(u16, Value)> {
    let body = json!({"model": name, "max_tokens": 8,
                      "messages": [{"role": "user", "content": "Say ok."}]});
    // Generous: a small card can take minutes on its first request.
    let mut res = agent(300).post(format!("{url}/chat/completions")).send_json(&body)?;
    Ok((res.status().as_u16(), res.body_mut().read_json().unwrap_or(Value::Null)))
}

/// Check the names, the context window and the profiles. Returns whether everything passed.
pub fn check(roster: &Roster, url: &str, hermes: &Hermes, agents: &[String], out: &mut impl Write) -> Result<bool> {
    if !listed_names(url).is_ok_and(|names| names == NAMES) {
        writeln!(out, "FAIL  no proxy at {url}: run scripts/kyber-models.sh setup")?;
        return Ok(false);
    }
    writeln!(out, "PASS  {url} lists {}", NAMES.join(", "))?;
    let mut ok = true;
    for name in NAMES {
        let slot = &roster.names[name];
        let (status, reply) = ask(url, name)?;
        let why = reply["error"]["message"].as_str().unwrap_or_default();
        let passed = match slot.backend {
            Some(_) => status == 200 && reply["choices"].get(0).is_some(),
            None => status == 404 && reply["error"]["code"] == "model_not_available",
        };
        ok &= passed;
        let mark = if passed { "PASS" } else { "FAIL" };
        match (&slot.backend, passed) {
            (Some(_), true) => writeln!(out, "{mark}  {name} answers")?,
            (None, true) => writeln!(out, "{mark}  {name} refuses at once: {why}")?,
            _ => writeln!(out, "{mark}  {name}: HTTP {status} {why}")?,
        }
    }
    if let Some(want) = roster.names[DEFAULT].context {
        let props = get(&format!("{}/props", url.trim_end_matches("/v1"))).unwrap_or_default();
        match props["default_generation_settings"]["n_ctx"].as_u64() {
            Some(have) if have < want => {
                ok = false;
                writeln!(out, "FAIL  context window is {have}, roster.yaml says {want}")?;
            }
            Some(have) => writeln!(out, "PASS  context window {have}")?,
            None => writeln!(out, "SKIP  context window: the engine has no /props")?,
        }
    }
    for agent in agents.iter().filter(|a| hermes.exists(a)) {
        if hermes.uses(agent, url) {
            writeln!(out, "PASS  {agent} uses the names")?;
        } else {
            writeln!(out, "WARN  {agent} doesn't use the names")?;
        }
    }
    Ok(ok)
}
