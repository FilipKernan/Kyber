//! Same cases as the old Python tests, plus a whole pass against a fake nvidia-smi.

use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::PermissionsExt;

use kyber_monitor::*;

const SMI: &str = "0, Tesla V100-SXM2-32GB, 45, 50, 1200, 32768, 3, 16, 0, 0, 550.54.15
1, Tesla V100-SXM2-32GB, 86, [N/A], 32000, 32768, 1, 8, 3, 1, 550.54.15
";

const CFG: &str = r#"
[gpu]
expected_count = 2
[thresholds]
pcie_width_min = 16
pcie_gen_min = 3
[pins]
driver = "550.54.15"
[endpoint]
base_url = "http://x/v1"
expected_models = ["qwen-27b"]
"#;

fn cfg(extra: &str) -> Config {
    toml::from_str(&format!("{extra}\n{CFG}")).unwrap()
}

fn snap() -> Snapshot {
    Snapshot {
        gpus: parse_smi_csv(SMI),
        disks: BTreeMap::from([("/".to_string(), 50.0)]),
        models: Some(vec!["other".into()]),
        ..Default::default()
    }
}

fn keys(alerts: &[Alert]) -> HashMap<String, Level> {
    alerts.iter().map(|a| (a.key.clone(), a.level)).collect()
}

#[test]
fn parse_smi() {
    let g = parse_smi_csv(SMI);
    assert_eq!(g[0].hbm_temp_c, Some(50.0));
    assert_eq!(g[1].hbm_temp_c, None);
    assert_eq!(g[1].pcie_width, Some(8));
    assert!((g[1].vram_pct().unwrap() - 97.66).abs() < 0.01);
}

#[test]
fn nvcc() {
    assert_eq!(
        parse_nvcc_version("Cuda compilation tools, release 12.9, V12.9.86").as_deref(),
        Some("12.9")
    );
    assert_eq!(parse_nvcc_version("nope"), None);
}

#[test]
fn bad_gpu_flags() {
    let k = keys(&check(&snap(), &cfg("")));
    assert_eq!(k["gpu1:temp"], Level::Crit);
    assert_eq!(k["gpu1:ecc_unc"], Level::Crit);
    assert_eq!(k["gpu1:ecc_cor"], Level::Warn);
    assert_eq!(k["gpu1:pcie"], Level::Warn);
    assert_eq!(k["gpu1:pciegen"], Level::Warn); // gen 1 while VRAM > 50%
    assert_eq!(k["gpu1:vram"], Level::Warn);
    assert_eq!(k["endpoint:model:qwen-27b"], Level::Warn);
    assert!(!k.contains_key("gpu0:temp"));
    assert!(!k.contains_key("pin:driver"));
}

#[test]
fn messages_read_like_before() {
    let alerts = check(&snap(), &cfg(""));
    let msg = |key: &str| alerts.iter().find(|a| a.key == key).unwrap().message.clone();
    assert_eq!(msg("gpu1:temp"), "GPU1 core 86°C");
    assert_eq!(msg("gpu1:pcie"), "GPU1 PCIe x8, expected x16");
    assert_eq!(msg("gpu1:vram"), "GPU1 VRAM 98% used");
}

#[test]
fn endpoint_down_and_count() {
    let mut s = snap();
    s.models = None;
    s.gpus.truncate(1);
    let k = keys(&check(&s, &cfg("")));
    assert_eq!(k["endpoint:down"], Level::Crit);
    assert_eq!(k["gpu:count"], Level::Crit);
}

#[test]
fn no_count_alert_when_smi_itself_failed() {
    let mut s = snap();
    s.gpus.clear();
    s.errors.push("nvidia-smi failed: can't run nvidia-smi".into());
    let k = keys(&check(&s, &cfg("")));
    assert_eq!(k["collector:nvidia-smi failed"], Level::Warn);
    assert!(!k.contains_key("gpu:count"));
}

#[test]
fn driver_pin() {
    let c: Config = toml::from_str(&CFG.replace("550.54.15", "535.0")).unwrap();
    assert!(keys(&check(&snap(), &c)).contains_key("pin:driver"));
}

#[test]
fn disk_levels() {
    let mut s = snap();
    s.disks = BTreeMap::from([("/".into(), 4.0), ("/models".into(), 9.5)]);
    let k = keys(&check(&s, &cfg("")));
    assert_eq!(k["disk:/"], Level::Crit);
    assert_eq!(k["disk:/models"], Level::Warn);
}

#[test]
fn fires_once_then_clears() {
    let a = Alert {
        key: "gpu0:temp".into(),
        level: Level::Warn,
        message: "hot".into(),
    };
    let (fired, cleared) = diff_alerts(&BTreeMap::new(), std::slice::from_ref(&a));
    assert_eq!(fired, vec![a.clone()]);
    assert!(cleared.is_empty());
    let active = BTreeMap::from([(a.key.clone(), a.state_value())]);
    assert_eq!(diff_alerts(&active, std::slice::from_ref(&a)), (vec![], vec![]));
    assert_eq!(diff_alerts(&active, &[]), (vec![], vec!["gpu0:temp".to_string()]));
}

#[test]
fn escalation_refires() {
    let active = BTreeMap::from([("gpu0:temp".to_string(), "warn|hot".to_string())]);
    let b = Alert {
        key: "gpu0:temp".into(),
        level: Level::Crit,
        message: "hotter".into(),
    };
    assert_eq!(diff_alerts(&active, std::slice::from_ref(&b)).0, vec![b]);
}

#[test]
fn crit_first_then_cleared() {
    let warn = Alert {
        key: "a".into(),
        level: Level::Warn,
        message: "w".into(),
    };
    let crit = Alert {
        key: "z".into(),
        level: Level::Crit,
        message: "c".into(),
    };
    let m = format_message(&[warn, crit], &["old".into()], "rig");
    assert_eq!(m, "[kyber-rig rig]\n🔴 c\n🟡 w\n🟢 cleared: old");
}

#[test]
fn whole_pass_with_fake_smi_dedups_and_sends() {
    let tmp = tempfile::tempdir().unwrap();
    let smi = tmp.path().join("nvidia-smi");
    std::fs::write(&smi, format!("#!/bin/sh\ncat <<'EOF'\n{SMI}EOF\n")).unwrap();
    std::fs::set_permissions(&smi, std::fs::Permissions::from_mode(0o755)).unwrap();
    let sink = tmp.path().join("sent.txt");
    let c: Config = toml::from_str(&format!(
        r#"
host = "test"
nvidia_smi = "{}"
[gpu]
expected_count = 2
[disk]
mounts = ["/"]
[thresholds]
disk_free_warn_pct = 0
disk_free_crit_pct = 0
[alerts]
command = ["sh", "-c", "cat >> {}"]
"#,
        smi.display(),
        sink.display()
    ))
    .unwrap();
    let state = tmp.path().join("state/active.json");

    let mut out = Vec::new();
    assert_eq!(run_once(&c, &state, false, &mut out).unwrap(), 2);
    let printed = String::from_utf8(out).unwrap();
    assert!(printed.starts_with("[kyber-rig test]\n🔴 "), "{printed}");
    assert!(printed.contains("🔴 GPU1 core 86°C\n"), "{printed}");
    assert_eq!(std::fs::read_to_string(&sink).unwrap(), printed.trim_end());

    // Same problems on the next pass: nothing printed or sent, same exit code.
    let mut out = Vec::new();
    assert_eq!(run_once(&c, &state, false, &mut out).unwrap(), 2);
    assert!(out.is_empty());

    // Dry run with a cleared state prints but neither sends nor saves.
    std::fs::remove_file(&state).unwrap();
    std::fs::remove_file(&sink).unwrap();
    let mut out = Vec::new();
    run_once(&c, &state, true, &mut out).unwrap();
    assert!(!out.is_empty());
    assert!(!sink.exists() && !state.exists());
}

#[test]
fn python_era_state_file_still_reads() {
    // json.dumps escapes non-ASCII; the alert must not re-fire after the switch.
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("active.json");
    std::fs::write(&state, r#"{"gpu1:temp": "crit|GPU1 core 86\u00b0C"}"#).unwrap();
    let s = Snapshot {
        gpus: parse_smi_csv(&SMI.lines().nth(1).unwrap().replace("1, 8, 3, 1", "3, 16, 0, 0")),
        ..Default::default()
    };
    let c: Config = toml::from_str("").unwrap();
    let mut out = Vec::new();
    evaluate(&s, &c, &state, false, &mut out).unwrap();
    let printed = String::from_utf8(out).unwrap();
    assert!(!printed.contains("core 86"), "{printed}");
}
