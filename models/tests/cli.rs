//! The `kyber-models` command, with a stub hermes, a fake llama-server and a throwaway HOME.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

/// `hermes -p NAME config set model.KEY VALUE`, writing config.yaml as JSON (which is YAML).
const HERMES: &str = r#"#!/usr/bin/env python3
import json, os, sys
a = sys.argv[1:]
open(os.path.join(os.environ["HOME"], "hermes.calls"), "a").write(" ".join(a) + "\n")
path = os.path.join(os.environ["HOME"], ".hermes/profiles", a[1], "config.yaml")
cfg = json.load(open(path)) if os.path.exists(path) else {}
cfg.setdefault("model", {})[a[4].split(".")[1]] = a[5]
json.dump(cfg, open(path, "w"))
"#;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Answers every request like a one-model llama-server.
fn backend() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut stream = stream;
                let mut seen = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap_or(0);
                    seen.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&seen).to_lowercase();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        if n == 0 { return } else { continue }
                    };
                    let want: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map_or(0, |v| v.trim().parse().unwrap());
                    if body.len() >= want || n == 0 {
                        break;
                    }
                }
                let reply = json!({"choices": [{"message": {"content": "ok"}}],
                                   "default_generation_settings": {"n_ctx": 65536}})
                .to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            });
        }
    });
    port
}

struct World {
    home: TempDir,
    port: u16,
    backend: u16,
}

impl Drop for World {
    fn drop(&mut self) {
        self.run(&["stop"]);
    }
}

impl World {
    fn new(backend: u16) -> World {
        let w = World {
            home: TempDir::new().unwrap(),
            port: free_port(),
            backend,
        };
        fs::write(w.path("hermes"), HERMES).unwrap();
        fs::set_permissions(w.path("hermes"), fs::Permissions::from_mode(0o755)).unwrap();
        w.roster("needs the rig");
        w
    }

    fn roster(&self, why: &str) {
        let (port, backend) = (self.port, self.backend);
        fs::write(
            self.path("roster.yaml"),
            format!(
                "listen: 127.0.0.1:{port}
names:
  kyber-daily:
    backend: http://127.0.0.1:{backend}/v1
    context: 65536
  kyber-heavy:
    unavailable: {why}
  kyber-overnight:
    unavailable: {why}
"
            ),
        )
        .unwrap();
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.home.path().join(rel)
    }

    fn profile(&self, name: &str, config: Value) {
        let dir = self.path(".hermes/profiles").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.yaml"), config.to_string()).unwrap();
    }

    fn model_of(&self, name: &str) -> Value {
        let text = fs::read_to_string(self.path(".hermes/profiles").join(name).join("config.yaml")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["model"].clone()
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.path("hermes.calls")).unwrap_or_default()
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kyber-models"))
            .args(args)
            .env("HOME", self.home.path())
            .env_remove("HERMES_HOME")
            .env_remove("XDG_STATE_HOME")
            .env("KYBER_ROSTER", self.path("roster.yaml"))
            .env("HERMES_BIN", self.path("hermes"))
            .env("KYBER_SYSTEMCTL", self.systemctl())
            .output()
            .unwrap()
    }

    /// `false` (no service) unless a test installed a fake.
    fn systemctl(&self) -> PathBuf {
        let fake = self.path("systemctl");
        if fake.exists() { fake } else { PathBuf::from("false") }
    }

    /// A kyber-models.service that is running: `restart` and `stop` drive a real `serve`.
    fn install_service(&self) {
        let (bin, home) = (env!("CARGO_BIN_EXE_kyber-models"), self.home.path().display());
        let script = format!(
            r#"#!/bin/sh
echo "$*" >>"{home}/systemctl.calls"
stop() {{ [ -f "{home}/service.pid" ] && kill "$(cat "{home}/service.pid")" && rm "{home}/service.pid"; sleep 0.2; }}
case "$2" in
  restart) stop; KYBER_ROSTER="{home}/roster.yaml" "{bin}" serve >/dev/null 2>&1 </dev/null & echo $! >"{home}/service.pid" ;;
  stop) stop ;;
esac
exit 0
"#
        );
        fs::write(self.path("systemctl"), script).unwrap();
        fs::set_permissions(self.path("systemctl"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let text = said(&out);
        assert!(out.status.success(), "{text}");
        text
    }
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn local(port: u16) -> Value {
    json!({"model": {"provider": "custom", "base_url": format!("http://127.0.0.1:{port}/v1"), "default": "ornith"}})
}

#[test]
fn setup_points_kyber_profiles_and_pi_at_the_names_and_can_rerun() {
    let w = World::new(backend());
    w.profile("kyber-lab", local(w.backend)); // what kyber-up leaves behind
    w.profile("scout", json!({})); // made by kyber-bots, no model yet
    w.profile(
        "dispatcher",
        json!({"model": {"provider": "auto", "base_url": "https://openrouter.ai/api/v1"}}),
    );
    let elsewhere = json!({"model": {"provider": "custom", "base_url": "http://127.0.0.1:9999/v1", "default": "x"}});
    w.profile("brief", elsewhere.clone());
    w.profile("rachel-notes", elsewhere.clone()); // not in bots.toml
    fs::create_dir_all(w.path(".pi/agent")).unwrap();
    let pi = w.path(".pi/agent/models.json");
    fs::write(&pi, r#"{"providers": {"other": {"baseUrl": "http://x"}}}"#).unwrap();

    let text = w.ok(&["setup"]);
    for name in ["kyber-lab", "scout", "dispatcher"] {
        let model = w.model_of(name);
        assert_eq!(model["provider"], "custom", "{name}");
        assert_eq!(model["base_url"], w.url(), "{name}");
        assert_eq!(model["default"], "kyber-daily", "{name}");
    }
    assert_eq!(w.model_of("brief"), elsewhere["model"]);
    assert_eq!(w.model_of("rachel-notes"), elsewhere["model"]);
    assert!(text.contains("brief") && text.contains("left alone"), "{text}");
    assert!(
        !w.path(".hermes/profiles/critic").exists(),
        "setup doesn't create profiles"
    );

    let models: Value = serde_json::from_str(&fs::read_to_string(&pi).unwrap()).unwrap();
    assert_eq!(models["providers"]["other"]["baseUrl"], "http://x");
    let local = &models["providers"]["kyber-local"];
    assert_eq!(local["baseUrl"], w.url());
    let ids: Vec<&str> = local["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert_eq!(ids, ["kyber-daily", "kyber-heavy", "kyber-overnight"]);
    assert_eq!(local["models"][0]["contextWindow"], 65536);

    let pid = fs::read_to_string(w.path(".local/state/kyber/models.pid")).unwrap();
    let calls = w.calls();
    let files = fs::read_dir(w.path(".pi/agent")).unwrap().count();
    w.ok(&["setup"]);
    assert_eq!(w.calls(), calls, "nothing left to change");
    assert_eq!(
        fs::read_to_string(w.path(".local/state/kyber/models.pid")).unwrap(),
        pid
    );
    assert_eq!(fs::read_dir(w.path(".pi/agent")).unwrap().count(), files);

    // A name you picked yourself stays.
    w.profile(
        "scout",
        json!({"model": {"provider": "custom", "base_url": w.url(), "default": "kyber-heavy"}}),
    );
    w.ok(&["setup"]);
    assert_eq!(w.model_of("scout")["default"], "kyber-heavy");
}

#[test]
fn a_profile_you_name_is_switched_even_if_it_points_elsewhere() {
    let w = World::new(backend());
    w.profile("rachel-lab", local(9999));
    w.ok(&["setup", "--profile", "rachel-lab"]);
    assert_eq!(w.model_of("rachel-lab")["base_url"], w.url());
    let out = w.run(&["setup", "--profile", "nobody"]);
    assert!(!out.status.success() && said(&out).contains("nobody"));
}

#[test]
fn editing_the_roster_restarts_the_proxy() {
    let w = World::new(backend());
    w.ok(&["setup"]);
    let pid = fs::read_to_string(w.path(".local/state/kyber/models.pid")).unwrap();
    w.roster("still waiting");
    w.ok(&["setup"]);
    assert_ne!(
        fs::read_to_string(w.path(".local/state/kyber/models.pid")).unwrap(),
        pid
    );
}

#[test]
fn check_fails_when_the_model_server_is_down() {
    let w = World::new(9);
    let out = w.run(&["setup"]);
    assert!(!out.status.success());
    assert!(said(&out).contains("FAIL  kyber-daily"), "{}", said(&out));
    assert!(said(&out).contains("PASS  kyber-heavy"), "{}", said(&out));
}

#[test]
fn a_taken_port_changes_nothing() {
    let w = World::new(backend());
    let _squatter = TcpListener::bind(("127.0.0.1", w.port)).unwrap();
    w.profile("kyber-lab", local(w.backend));
    let out = w.run(&["setup"]);
    assert!(!out.status.success() && said(&out).contains("in use"), "{}", said(&out));
    assert_eq!(w.calls(), "");
}

#[test]
fn stop_stops_the_proxy() {
    let w = World::new(backend());
    w.ok(&["setup"]);
    w.ok(&["stop"]);
    assert!(TcpListener::bind(("127.0.0.1", w.port)).is_ok());
    assert!(!w.run(&["check"]).status.success());
}

// With kyber-models.service installed, systemd owns the proxy: starting a second one here
// would fail on the taken port, and killing it would only make systemd bring it back.
#[test]
fn with_the_service_active_setup_restarts_it_and_stop_stops_it() {
    let w = World::new(backend());
    w.install_service();
    let text = w.ok(&["setup"]);
    assert!(text.contains("service"), "{text}");
    let calls = || fs::read_to_string(w.path("systemctl.calls")).unwrap();
    assert!(calls().contains("--user restart kyber-models.service"), "{}", calls());
    assert!(!w.path(".local/state/kyber/models.pid").exists());
    assert!(w.ok(&["stop"]).contains("stopped"));
    assert!(calls().contains("--user stop kyber-models.service"), "{}", calls());
}
