//! Kyber rig monitor: plain checks, no LLM.
//!
//! Watches GPU temps (core + HBM), VRAM, ECC errors, PCIe link, disk space,
//! pinned driver/CUDA versions, and whether the expected models are loaded on
//! the local endpoint. Sends an alert when a check starts failing and again when
//! it clears, so a stuck problem doesn't spam your phone.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::Deserialize;

// ------------------------------------------------------------------------- config

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Config {
    pub host: String,
    pub nvidia_smi: String,
    pub gpu: GpuCfg,
    pub thresholds: Thresholds,
    pub disk: DiskCfg,
    pub pins: Pins,
    pub endpoint: EndpointCfg,
    pub alerts: AlertsCfg,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: "rig".into(),
            nvidia_smi: "nvidia-smi".into(),
            gpu: GpuCfg::default(),
            thresholds: Thresholds::default(),
            disk: DiskCfg::default(),
            pins: Pins::default(),
            endpoint: EndpointCfg::default(),
            alerts: AlertsCfg::default(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct GpuCfg {
    pub expected_count: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct Thresholds {
    pub gpu_temp_warn_c: f64,
    pub gpu_temp_crit_c: f64,
    pub hbm_temp_warn_c: f64,
    pub hbm_temp_crit_c: f64,
    pub vram_warn_pct: f64,
    pub ecc_corrected_warn: f64,
    /// unset or 0 = don't check
    pub pcie_width_min: Option<f64>,
    /// unset or 0 = don't check; only checked under load
    pub pcie_gen_min: Option<f64>,
    pub disk_free_warn_pct: f64,
    pub disk_free_crit_pct: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            gpu_temp_warn_c: 80.0,
            gpu_temp_crit_c: 85.0,
            hbm_temp_warn_c: 85.0,
            hbm_temp_crit_c: 90.0,
            vram_warn_pct: 97.0,
            ecc_corrected_warn: 1.0,
            pcie_width_min: None,
            pcie_gen_min: None,
            disk_free_warn_pct: 10.0,
            disk_free_crit_pct: 5.0,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct DiskCfg {
    pub mounts: Vec<String>,
}

impl Default for DiskCfg {
    fn default() -> Self {
        Self {
            mounts: vec!["/".into()],
        }
    }
}

/// Empty string = don't check.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Pins {
    pub driver: String,
    pub cuda_toolkit: String,
}

/// Empty base_url = don't check.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct EndpointCfg {
    pub base_url: String,
    pub expected_models: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AlertsCfg {
    /// The message goes to this command's stdin. Empty = stdout only.
    pub command: Vec<String>,
}

pub fn load_config(path: &Path) -> anyhow::Result<Config> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

// --------------------------------------------------------------------------- data

pub const SMI_FIELDS: [&str; 11] = [
    "index",
    "name",
    "temperature.gpu",
    "temperature.memory", // HBM temperature on V100
    "memory.used",
    "memory.total",
    "pcie.link.gen.current",
    "pcie.link.width.current",
    "ecc.errors.corrected.volatile.total",
    "ecc.errors.uncorrected.volatile.total",
    "driver_version",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Gpu {
    pub index: u32,
    pub name: String,
    pub temp_c: Option<f64>,
    pub hbm_temp_c: Option<f64>,
    pub mem_used_mib: Option<f64>,
    pub mem_total_mib: Option<f64>,
    pub pcie_gen: Option<i64>,
    pub pcie_width: Option<i64>,
    pub ecc_corrected: Option<i64>,
    pub ecc_uncorrected: Option<i64>,
    pub driver: Option<String>,
}

impl Gpu {
    pub fn vram_pct(&self) -> Option<f64> {
        match (self.mem_used_mib, self.mem_total_mib) {
            (Some(used), Some(total)) if total != 0.0 => Some(100.0 * used / total),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    /// stable id, used for de-duplication
    pub key: String,
    pub level: Level,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Warn,
    Crit,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Warn => "warn",
            Level::Crit => "crit",
        }
    }
}

impl Alert {
    fn new(key: impl Into<String>, level: Level, message: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            level,
            message: message.into(),
        }
    }

    /// What the state file stores per key; a change here re-fires the alert.
    pub fn state_value(&self) -> String {
        format!("{}|{}", self.level.as_str(), self.message)
    }
}

#[derive(Debug, Default)]
pub struct Snapshot {
    pub gpus: Vec<Gpu>,
    /// mount -> free %
    pub disks: BTreeMap<String, f64>,
    /// None = endpoint unreachable
    pub models: Option<Vec<String>>,
    pub cuda_toolkit: Option<String>,
    /// collector failures
    pub errors: Vec<String>,
}

// --------------------------------------------------------------------------- parsing

fn num<T: std::str::FromStr>(v: &str) -> Option<T> {
    let v = v.trim();
    if v.is_empty() || v.starts_with('[') || v.eq_ignore_ascii_case("N/A") || v.eq_ignore_ascii_case("NOT SUPPORTED") {
        return None;
    }
    v.parse().ok()
}

/// Parse `nvidia-smi --query-gpu=<SMI_FIELDS> --format=csv,noheader,nounits`.
pub fn parse_smi_csv(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter_map(|line| {
            let r: Vec<&str> = line.split(',').map(str::trim).collect();
            if r.len() < SMI_FIELDS.len() || r[0].is_empty() {
                return None;
            }
            Some(Gpu {
                index: r[0].parse().ok()?,
                name: r[1].to_string(),
                temp_c: num(r[2]),
                hbm_temp_c: num(r[3]),
                mem_used_mib: num(r[4]),
                mem_total_mib: num(r[5]),
                pcie_gen: num(r[6]),
                pcie_width: num(r[7]),
                ecc_corrected: num(r[8]),
                ecc_uncorrected: num(r[9]),
                driver: Some(r[10].to_string()).filter(|d| !d.is_empty()),
            })
        })
        .collect()
}

/// `Cuda compilation tools, release 12.9, V12.9.86` -> `12.9`.
pub fn parse_nvcc_version(text: &str) -> Option<String> {
    let rest = &text[text.find("release ")? + "release ".len()..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let v = &rest[..end];
    let (major, minor) = v.split_once('.')?;
    let minor: String = minor.chars().take_while(char::is_ascii_digit).collect();
    if major.is_empty() || minor.is_empty() {
        return None;
    }
    Some(format!("{major}.{minor}"))
}

// --------------------------------------------------------------------------- collectors

/// Run a command with a time limit, optionally feeding stdin. Returns (exit ok, stdout).
/// `stderr` says where the command's error output goes.
fn run_cmd(argv: &[String], stdin: Option<&str>, timeout: Duration, stderr: Stdio) -> anyhow::Result<(bool, String)> {
    let (prog, args) = argv.split_first().context("empty command")?;
    let mut child = Command::new(prog)
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn()
        .with_context(|| format!("can't run {prog}"))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let text = text.to_string();
        thread::spawn(move || pipe.write_all(text.as_bytes()));
    }
    let mut pipe = child.stdout.take().expect("stdout is piped");
    let reader = thread::spawn(move || {
        let mut s = String::new();
        let _ = pipe.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{prog} timed out after {}s", timeout.as_secs());
        }
        thread::sleep(Duration::from_millis(20));
    };
    let out = reader.join().unwrap_or_default();
    Ok((status.success(), out))
}

fn disk_free_pct(mount: &str) -> anyhow::Result<f64> {
    let st = nix::sys::statvfs::statvfs(mount)?;
    let frag = st.fragment_size() as f64;
    let total = st.blocks() as f64 * frag;
    let free = st.blocks_available() as f64 * frag;
    if total == 0.0 {
        bail!("zero-size filesystem");
    }
    Ok(100.0 * free / total)
}

fn fetch_models(base_url: &str) -> Option<Vec<String>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let v: serde_json::Value = agent
        .get(format!("{}/models", base_url.trim_end_matches('/')))
        .call()
        .ok()?
        .body_mut()
        .read_json()
        .ok()?;
    match v.get("data") {
        None => Some(Vec::new()),
        Some(data) => data
            .as_array()?
            .iter()
            .map(|m| m["id"].as_str().map(String::from))
            .collect(),
    }
}

pub fn collect(cfg: &Config) -> Snapshot {
    let mut snap = Snapshot::default();

    let smi = vec![
        cfg.nvidia_smi.clone(),
        format!("--query-gpu={}", SMI_FIELDS.join(",")),
        "--format=csv,noheader,nounits".into(),
    ];
    match run_cmd(&smi, None, Duration::from_secs(20), Stdio::null()) {
        Ok((true, out)) => snap.gpus = parse_smi_csv(&out),
        Ok((false, _)) => snap.errors.push("nvidia-smi failed: non-zero exit".into()),
        Err(e) => snap.errors.push(format!("nvidia-smi failed: {e:#}")),
    }

    for mount in &cfg.disk.mounts {
        match disk_free_pct(mount) {
            Ok(free) => {
                snap.disks.insert(mount.clone(), free);
            }
            Err(e) => snap.errors.push(format!("disk {mount}: {e}")),
        }
    }

    if !cfg.endpoint.base_url.is_empty() {
        snap.models = fetch_models(&cfg.endpoint.base_url);
    }

    if !cfg.pins.cuda_toolkit.is_empty() {
        let nvcc = ["nvcc".into(), "--version".into()];
        match run_cmd(&nvcc, None, Duration::from_secs(10), Stdio::null()) {
            Ok((_, out)) => snap.cuda_toolkit = parse_nvcc_version(&out),
            Err(_) => snap.errors.push("nvcc not found".into()),
        }
    }

    snap
}

// --------------------------------------------------------------------------- checks

/// Threshold set and non-zero.
fn set(v: Option<f64>) -> Option<f64> {
    v.filter(|&x| x != 0.0)
}

pub fn check(snap: &Snapshot, cfg: &Config) -> Vec<Alert> {
    use Level::{Crit, Warn};
    let t = &cfg.thresholds;
    let pins = &cfg.pins;
    let mut alerts = Vec::new();

    for err in &snap.errors {
        let head = err.split(':').next().unwrap_or(err);
        alerts.push(Alert::new(format!("collector:{head}"), Warn, err.clone()));
    }

    if let Some(expected) = cfg.gpu.expected_count
        && snap.gpus.len() != expected
        && !snap.errors.iter().any(|e| e.contains("nvidia-smi"))
    {
        alerts.push(Alert::new(
            "gpu:count",
            Crit,
            format!("{} GPUs visible, expected {expected}", snap.gpus.len()),
        ));
    }

    for g in &snap.gpus {
        let i = g.index;
        let p = format!("gpu{i}");
        if let Some(temp) = g.temp_c {
            let msg = format!("GPU{i} core {temp:.0}°C");
            if temp >= t.gpu_temp_crit_c {
                alerts.push(Alert::new(format!("{p}:temp"), Crit, msg));
            } else if temp >= t.gpu_temp_warn_c {
                alerts.push(Alert::new(format!("{p}:temp"), Warn, msg));
            }
        }

        if let Some(hbm) = g.hbm_temp_c {
            let msg = format!("GPU{i} HBM {hbm:.0}°C");
            if hbm >= t.hbm_temp_crit_c {
                alerts.push(Alert::new(format!("{p}:hbm"), Crit, msg));
            } else if hbm >= t.hbm_temp_warn_c {
                alerts.push(Alert::new(format!("{p}:hbm"), Warn, msg));
            }
        }

        if let Some(pct) = g.vram_pct()
            && pct >= t.vram_warn_pct
        {
            alerts.push(Alert::new(
                format!("{p}:vram"),
                Warn,
                format!("GPU{i} VRAM {pct:.0}% used"),
            ));
        }

        if let Some(n) = g.ecc_uncorrected.filter(|&n| n != 0) {
            alerts.push(Alert::new(
                format!("{p}:ecc_unc"),
                Crit,
                format!("GPU{i} {n} uncorrected ECC errors (HBM overclock? roll back)"),
            ));
        }
        if let Some(n) = g.ecc_corrected.filter(|&n| n != 0)
            && n as f64 >= t.ecc_corrected_warn
        {
            alerts.push(Alert::new(
                format!("{p}:ecc_cor"),
                Warn,
                format!("GPU{i} {n} corrected ECC errors"),
            ));
        }

        // Idle GPUs drop link gen to save power; only width is a reliable idle signal.
        if let (Some(want_w), Some(width)) = (set(t.pcie_width_min), g.pcie_width)
            && (width as f64) < want_w
        {
            alerts.push(Alert::new(
                format!("{p}:pcie"),
                Warn,
                format!("GPU{i} PCIe x{width}, expected x{want_w}"),
            ));
        }
        if let (Some(want_gen), Some(gen_)) = (set(t.pcie_gen_min), g.pcie_gen)
            && (gen_ as f64) < want_gen
            && g.vram_pct().unwrap_or(0.0) > 50.0
        {
            alerts.push(Alert::new(
                format!("{p}:pciegen"),
                Warn,
                format!("GPU{i} PCIe Gen{gen_} under load"),
            ));
        }

        // One alert for the whole rig, not one per GPU.
        if let Some(driver) = &g.driver
            && !pins.driver.is_empty()
            && *driver != pins.driver
            && !alerts.iter().any(|a| a.key == "pin:driver")
        {
            alerts.push(Alert::new(
                "pin:driver",
                Crit,
                format!("Driver {driver}, pinned {}", pins.driver),
            ));
        }
    }

    for (mount, &free) in &snap.disks {
        let msg = format!("{mount} {free:.1}% free");
        if free <= t.disk_free_crit_pct {
            alerts.push(Alert::new(format!("disk:{mount}"), Crit, msg));
        } else if free <= t.disk_free_warn_pct {
            alerts.push(Alert::new(format!("disk:{mount}"), Warn, msg));
        }
    }

    if let Some(cuda) = &snap.cuda_toolkit
        && !pins.cuda_toolkit.is_empty()
        && *cuda != pins.cuda_toolkit
    {
        alerts.push(Alert::new(
            "pin:cuda",
            Crit,
            format!("CUDA toolkit {cuda}, pinned {}", pins.cuda_toolkit),
        ));
    }

    let ep = &cfg.endpoint;
    if !ep.base_url.is_empty() {
        match &snap.models {
            None => alerts.push(Alert::new(
                "endpoint:down",
                Crit,
                format!("Model endpoint {} unreachable", ep.base_url),
            )),
            Some(models) => {
                for m in &ep.expected_models {
                    if !models.contains(m) {
                        alerts.push(Alert::new(
                            format!("endpoint:model:{m}"),
                            Warn,
                            format!("Model '{m}' not loaded"),
                        ));
                    }
                }
            }
        }
    }

    alerts
}

// --------------------------------------------------------------------------- de-dup + sinks

/// Readings that move from pass to pass. Their message carries the number, so only a change
/// of level counts as news; otherwise one degree of jitter would send again.
fn is_reading(key: &str) -> bool {
    key.starts_with("disk:")
        || key.starts_with("collector:")
        || [":temp", ":hbm", ":vram", ":pciegen"].iter().any(|s| key.ends_with(s))
}

fn level_of(state_value: &str) -> &str {
    state_value.split('|').next().unwrap_or_default()
}

/// Return (new or changed alerts, keys that cleared). `active` maps key -> last `level|message`.
pub fn diff_alerts(active: &BTreeMap<String, String>, current: &[Alert]) -> (Vec<Alert>, Vec<String>) {
    let fired = current
        .iter()
        .filter(|a| match active.get(&a.key) {
            None => true,
            Some(old) if is_reading(&a.key) => level_of(old) != a.level.as_str(),
            Some(old) => *old != a.state_value(),
        })
        .cloned()
        .collect();
    let cleared = active
        .keys()
        .filter(|k| !current.iter().any(|a| &a.key == *k))
        .cloned()
        .collect();
    (fired, cleared)
}

/// True when this pass couldn't look at what `key` is about, so its absence from the
/// current alerts says nothing about whether the problem went away.
fn unseen(key: &str, snap: &Snapshot, cfg: &Config) -> bool {
    let smi_failed = snap.errors.iter().any(|e| e.starts_with("nvidia-smi"));
    if key == "gpu:count" {
        return smi_failed;
    }
    if key == "pin:driver" {
        return !cfg.pins.driver.is_empty() && snap.gpus.is_empty();
    }
    if key == "pin:cuda" {
        return !cfg.pins.cuda_toolkit.is_empty() && snap.cuda_toolkit.is_none();
    }
    if key.starts_with("endpoint:model:") {
        return !cfg.endpoint.base_url.is_empty() && snap.models.is_none();
    }
    if let Some(mount) = key.strip_prefix("disk:") {
        return cfg.disk.mounts.iter().any(|m| m == mount) && !snap.disks.contains_key(mount);
    }
    let gpu = key
        .strip_prefix("gpu")
        .and_then(|rest| rest.split_once(':'))
        .and_then(|(index, _)| index.parse::<u32>().ok());
    match gpu {
        // A GPU that dropped off the bus is missing, not fixed.
        Some(index) => {
            let all_present = cfg.gpu.expected_count.is_some_and(|n| snap.gpus.len() >= n);
            !snap.gpus.iter().any(|g| g.index == index) && !all_present
        }
        None => false,
    }
}

pub fn format_message(fired: &[Alert], cleared: &[String], host: &str) -> String {
    let mut lines = vec![format!("[kyber-rig {host}]")];
    let mut fired: Vec<&Alert> = fired.iter().collect();
    fired.sort_by(|a, b| (a.level != Level::Crit, &a.key).cmp(&(b.level != Level::Crit, &b.key)));
    for a in fired {
        let dot = if a.level == Level::Crit { "🔴" } else { "🟡" };
        lines.push(format!("{dot} {}", a.message));
    }
    let mut cleared: Vec<&String> = cleared.iter().collect();
    cleared.sort();
    for k in cleared {
        lines.push(format!("🟢 cleared: {k}"));
    }
    lines.join("\n")
}

/// Print the message and hand it to the alert command. False means the command didn't take it.
pub fn send(message: &str, cfg: &Config, dry_run: bool, out: &mut impl Write) -> anyhow::Result<bool> {
    writeln!(out, "{message}")?;
    out.flush()?;
    if dry_run || cfg.alerts.command.is_empty() {
        return Ok(true);
    }
    // e.g. ["kyber-matrix", "send", "--room", "ops"]; message goes on stdin.
    let command = &cfg.alerts.command;
    match run_cmd(command, Some(message), Duration::from_secs(30), Stdio::inherit()) {
        Ok((ok, output)) => {
            out.write_all(output.as_bytes())?;
            if !ok {
                eprintln!("alert command failed: non-zero exit");
            }
            Ok(ok)
        }
        Err(e) => {
            eprintln!("alert command failed: {e:#}");
            Ok(false)
        }
    }
}

// --------------------------------------------------------------------------- one pass

/// Exit code: 0 ok, 1 any warning, 2 any critical.
pub fn evaluate(
    snap: &Snapshot,
    cfg: &Config,
    state_path: &Path,
    dry_run: bool,
    out: &mut impl Write,
) -> anyhow::Result<i32> {
    let active: BTreeMap<String, String> = if state_path.exists() {
        serde_json::from_str(&std::fs::read_to_string(state_path)?)
            .with_context(|| format!("reading {}", state_path.display()))?
    } else {
        BTreeMap::new()
    };
    let alerts = check(snap, cfg);
    let (fired, mut cleared) = diff_alerts(&active, &alerts);
    let kept: Vec<String> = cleared.iter().filter(|k| unseen(k, snap, cfg)).cloned().collect();
    cleared.retain(|k| !kept.contains(k));
    let mut delivered = true;
    if !fired.is_empty() || !cleared.is_empty() {
        delivered = send(&format_message(&fired, &cleared, &cfg.host), cfg, dry_run, out)?;
    }
    // After a failed send the old state stays, so the next pass says it all again.
    if !dry_run && delivered {
        if let Some(dir) = state_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut now: BTreeMap<&str, String> = alerts.iter().map(|a| (a.key.as_str(), a.state_value())).collect();
        for key in &kept {
            now.insert(key, active[key].clone());
        }
        std::fs::write(state_path, serde_json::to_string(&now)?)?;
    }
    Ok(if alerts.iter().any(|a| a.level == Level::Crit) {
        2
    } else if alerts.is_empty() {
        0
    } else {
        1
    })
}

pub fn run_once(cfg: &Config, state_path: &Path, dry_run: bool, out: &mut impl Write) -> anyhow::Result<i32> {
    evaluate(&collect(cfg), cfg, state_path, dry_run, out)
}
