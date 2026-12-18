use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use kyber_bots::{CronJob, Env, all_agents, deep_merge, load_bots, matrix_profiles, read_yaml, soul_text};
use serde_norway::{Mapping, Value};

fn bots_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

fn yaml(text: &str) -> Mapping {
    serde_norway::from_str(text).unwrap()
}

fn env() -> Env {
    Env {
        bots_dir: bots_dir(),
        repo: bots_dir().parent().unwrap().into(),
        hermes_home: "/nowhere".into(),
        hermes_bin: "hermes".into(),
        timezone: "America/Denver".into(),
    }
}

#[test]
fn deep_merge_rules() {
    let base = yaml("approvals: {mode: smart, deny: [a]}\nx: [1]\nkeep: 1\n");
    let over = yaml("approvals: {deny: [a, b]}\nx: [2]\nnew: {k: 1}\n");
    let out = deep_merge(&base, &over);
    assert_eq!(out["approvals"], Value::Mapping(yaml("mode: smart\ndeny: [a, b]\n")));
    assert_eq!(out["x"], Value::Sequence(vec![2.into()]));
    assert_eq!(out["keep"], Value::from(1));
    assert_eq!(
        base["approvals"]["deny"],
        Value::Sequence(vec!["a".into()]),
        "input untouched"
    );
    // only approvals.deny is a union; a deny list elsewhere is replaced
    let other = deep_merge(&yaml("tools: {deny: [a]}\n"), &yaml("tools: {deny: [b]}\n"));
    assert_eq!(other["tools"]["deny"], Value::Sequence(vec!["b".into()]));
}

#[test]
fn cron_cmd_is_paused_and_delivers_to_matrix() {
    let job = CronJob {
        name: "n".into(),
        schedule: "0 2 * * *".into(),
        prompt: "p".into(),
        deliver: None,
        timezone: None,
        skills: vec!["s".into()],
        workdir: None,
    };
    let cmd = env().cron_create_cmd("scout", &job);
    let after = |flag: &str| cmd[cmd.iter().position(|c| c == flag).unwrap() + 1].clone();
    assert!(cmd.contains(&"--paused".to_string()));
    assert_eq!(after("--deliver"), "matrix");
    assert_eq!(after("--timezone"), "America/Denver");
    assert_eq!(after("--skill"), "s");
    assert_eq!(cmd[1..3], ["-p", "scout"]);
}

#[test]
fn repo_bots_complete() {
    let file = load_bots(&bots_dir().join("profiles/bots.toml")).unwrap();
    assert_eq!(file.bots.len(), 9);
    let agents = all_agents(&file).unwrap();
    assert_eq!(agents.len(), 11);
    assert!(agents.contains(&"bench-2".to_string()) && agents.contains(&"critic-2".to_string()));
    let accounts = matrix_profiles(bots_dir().parent().unwrap())
        .unwrap()
        .expect("gateway/accounts.toml");
    for agent in &agents {
        assert!(accounts.contains(agent), "no Matrix account for {agent}");
    }
    for name in file.bots.keys() {
        assert!(
            bots_dir().join("profiles").join(name).join("SOUL.md").exists(),
            "{name}"
        );
        let overlay = bots_dir().join("profiles").join(name).join("overlay.yaml");
        assert!(overlay.exists(), "{name}");
        read_yaml(&overlay).unwrap();
    }
    read_yaml(&bots_dir().join("profiles/common.yaml")).unwrap();
}

#[test]
fn rejects_bad_bots_file() {
    let dir = tempfile::tempdir().unwrap();
    for bad in [
        "[bots.a]\ndescription = \"x\"\nagnet = \"y\"\n",
        "[bots.a]\ndescription = \"\"\n",
        "[bots.a]\ndescription = \"x\"\n[[bots.a.cron]]\nname = \"n\"\nschedule = \"0 2 * * *\"\n",
        "[bots.a]\ndescription = \"x\"\ninstances = 0\n",
        "[bots.a]\ndescription = \"x\"\ninstances = 9\n",
    ] {
        let p = dir.path().join("bots.toml");
        std::fs::write(&p, bad).unwrap();
        assert!(load_bots(&p).is_err(), "{bad}");
    }
}

#[test]
fn agent_names_and_clashes() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("bots.toml");
    std::fs::write(&p, "[bots.a]\ndescription = \"x\"\nagent = \"k\"\ninstances = 3\n").unwrap();
    let file = load_bots(&p).unwrap();
    assert_eq!(file.bots["a"].agents("a"), ["k", "k-2", "k-3"]);
    // a bot whose own name is another bot's second instance
    std::fs::write(
        &p,
        "[bots.b]\ndescription = \"x\"\ninstances = 2\n[bots.b-2]\ndescription = \"y\"\n",
    )
    .unwrap();
    assert!(all_agents(&load_bots(&p).unwrap()).is_err());
}

#[test]
fn soul_has_persona_rules_and_name() {
    let file = load_bots(&bots_dir().join("profiles/bots.toml")).unwrap();
    let soul = soul_text(&env(), "critic", &file.bots["critic"], "critic-2").unwrap();
    assert!(soul.starts_with("# Critic"));
    assert!(soul.contains("Build once, at the end"));
    assert!(soul.contains("nightly-<YYYY-MM-DD>"));
    assert!(soul.contains("Your Hermes agent name is `critic-2`. You are one of 2 agents"));
    let one = soul_text(&env(), "scout", &file.bots["scout"], "scout").unwrap();
    assert!(one.trim_end().ends_with("Your Hermes agent name is `scout`."));
}

#[test]
fn apply_with_fake_hermes() {
    let d = tempfile::tempdir().unwrap();
    let log = d.path().join("calls.log");
    let fake = d.path().join("hermes");
    std::fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
for a in "$@"; do printf '%s\037' "$a"; done >> '{log}'
printf '\n' >> '{log}'
if [ "$1" = profile ] && [ "$2" = create ]; then
  mkdir -p "$HERMES_HOME/profiles/$3"
  printf 'model: local/x\napprovals:\n  deny: [mine*]\n' > "$HERMES_HOME/profiles/$3/config.yaml"
fi
"#,
            log = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let home = d.path().join("h");
    let bin = env!("CARGO_BIN_EXE_kyber-bots");
    let run = |args: &[&str]| {
        let out = Command::new(bin)
            .args(args)
            .env("HERMES_HOME", &home)
            .env("KYBER_HERMES_BIN", &fake)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };

    let plan = run(&["plan", "scout"]);
    assert!(plan.contains("would add paused cron job: scout-nightly"), "{plan}");
    assert!(!home.join("profiles/scout").exists());

    // every instance gets an agent; only the first gets cron jobs
    let bench = run(&["plan", "bench"]);
    assert!(
        bench.contains("Hermes agent 'bench'") && bench.contains("Hermes agent 'bench-2'"),
        "{bench}"
    );

    run(&["apply", "scout", "reporter"]);
    let calls: Vec<Vec<String>> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| l.split('\u{1f}').filter(|s| !s.is_empty()).map(String::from).collect())
        .collect();
    let desc = load_bots(&bots_dir().join("profiles/bots.toml")).unwrap().bots["scout"]
        .description
        .clone();
    assert!(calls.contains(&vec![
        "profile".into(),
        "create".into(),
        "scout".into(),
        "--description".into(),
        desc
    ]));
    assert!(calls.iter().any(|c| c[..4] == ["-p", "scout", "cron", "create"]));
    assert!(calls.iter().any(|c| c[..4] == ["-p", "reporter", "cron", "create"]));

    let cfg_text = std::fs::read_to_string(home.join("profiles/reporter/config.yaml")).unwrap();
    assert!(cfg_text.starts_with("# Managed in part by Kyber"));
    let cfg = yaml(&cfg_text);
    assert_eq!(cfg["model"], Value::from("local/x"));
    assert_eq!(cfg["cron"]["allow_agent_scheduling"], Value::Bool(false));
    let deny = cfg["approvals"]["deny"].as_sequence().unwrap();
    assert!(deny.contains(&"mine*".into()) && deny.contains(&"git reset*".into()));
    assert!(deny.contains(&"git push*".into()) && !deny.contains(&"git commit*".into()));
    assert!(
        std::fs::read_to_string(home.join("profiles/reporter/SOUL.md"))
            .unwrap()
            .contains("Reporter")
    );
    assert!(
        std::fs::read_dir(home.join("profiles/reporter"))
            .unwrap()
            .any(|e| { e.unwrap().file_name().to_string_lossy().starts_with("config.yaml.bak-") })
    );

    // a second apply changes nothing and leaves the cron job alone once Hermes lists it
    std::fs::create_dir_all(home.join("profiles/scout/cron")).unwrap();
    std::fs::write(
        home.join("profiles/scout/cron/jobs.json"),
        r#"{"jobs":[{"name":"scout-nightly"}]}"#,
    )
    .unwrap();
    let again = run(&["apply", "scout"]);
    assert!(again.contains("config.yaml already up to date"), "{again}");
    assert!(again.contains("cron job scout-nightly already exists"), "{again}");

    let bad = Command::new(bin)
        .args(["plan", "nobody"])
        .env("HERMES_HOME", &home)
        .output()
        .unwrap();
    assert!(!bad.status.success());
}
