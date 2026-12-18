//! A fake Synapse and a fake model endpoint, then the whole flow through the binary.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::thread;

use kyber_route::{Bots, Guess, parse_answer, split_of};
use serde_json::{Value, json};

const ME: &str = "@filip:kyber";
const SCOUT: &str = "@scout:kyber";
const BENCH: &str = "@bench:kyber";

fn rooms() -> Value {
    json!({
        "!dm": {"members": [ME, SCOUT], "events": [
            {"event_id": "$1", "body": "find new MPC papers", "ts": 1000},
            {"event_id": "$2", "body": "fix typo", "ts": 1001, "replace": true}]},
        "!kyber": {"members": [ME, SCOUT, BENCH, "@monitor:kyber"], "events": [
            {"event_id": "$3", "body": "bench: replay yesterday's bag", "ts": 2000, "mentions": [BENCH]},
            {"event_id": "$4", "body": "morning all", "ts": 2001},
            {"event_id": "$5", "body": "@scout:kyber and @bench:kyber both look", "ts": 2002,
             "mentions": [SCOUT, BENCH]}]},
        "!other": {"members": [ME, "@friend:kyber"], "events": [{"event_id": "$6", "body": "hi", "ts": 3000}]},
    })
}

fn answer(req: &mut tiny_http::Request) -> Value {
    let rooms = rooms();
    let url = req.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    if *req.method() == tiny_http::Method::Post {
        let mut body = String::new();
        req.as_reader().read_to_string(&mut body).unwrap();
        let body: Value = serde_json::from_str(&body).unwrap();
        let text = body["messages"][1]["content"].as_str().unwrap();
        let bot = if text.contains("paper") { "scout" } else { "bench" };
        let content = format!(r#"Sure: {{"bot": "{bot}", "heavy": false}}"#);
        return json!({"model": "fake", "choices": [{"message": {"content": content}}]});
    }
    let auth = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .map(|h| h.value.to_string());
    assert_eq!(auth.as_deref(), Some("Bearer T"));
    if path.ends_with("/joined_rooms") {
        return json!({"joined_rooms": rooms.as_object().unwrap().keys().collect::<Vec<_>>()});
    }
    let room = path
        .split("/rooms/")
        .nth(1)
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .replace("%21", "!");
    let r = &rooms[&room];
    if path.ends_with("/joined_members") {
        let joined: BTreeMap<&str, Value> = r["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m.as_str().unwrap(), json!({})))
            .collect();
        return json!({"joined": joined});
    }
    let first = !query.contains("from="); // one page, then an empty one
    let mut chunk = vec![];
    for e in r["events"].as_array().unwrap().iter().filter(|_| first) {
        let mut c = json!({"msgtype": "m.text", "body": e["body"]});
        if let Some(m) = e.get("mentions") {
            c["m.mentions"] = json!({"user_ids": m});
        }
        if e.get("replace").is_some() {
            c["m.relates_to"] = json!({"rel_type": "m.replace"});
        }
        chunk.push(json!({"event_id": e["event_id"], "origin_server_ts": e["ts"], "content": c, "sender": ME}));
    }
    json!({"chunk": chunk, "end": if first { json!("next") } else { Value::Null }})
}

fn fake_server() -> String {
    let srv = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", srv.server_addr().to_ip().unwrap());
    thread::spawn(move || {
        for mut req in srv.incoming_requests() {
            let body = answer(&mut req).to_string();
            let header = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
            req.respond(tiny_http::Response::from_string(body).with_header(header))
                .unwrap();
        }
    });
    url
}

struct Env {
    tmp: tempfile::TempDir,
    url: String,
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join("bots.toml"),
            "[bots.lab]\ndescription = \"test\"\n[bots.scout]\ndescription = \"papers\"\n\
             [bots.bench]\ndescription = \"rosbag replays\"\n",
        )
        .unwrap();
        fs::create_dir(tmp.path().join("matrix")).unwrap();
        fs::write(
            tmp.path().join("matrix/filip.json"),
            json!({"user_id": ME, "access_token": "T"}).to_string(),
        )
        .unwrap();
        Env {
            tmp,
            url: fake_server(),
        }
    }

    fn path(&self, p: &str) -> std::path::PathBuf {
        self.tmp.path().join(p)
    }

    fn run(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_kyber-route"))
            .args(args)
            .env("KYBER_ROUTING_DIR", self.path("routing"))
            .env("KYBER_BOTS_TOML", self.path("bots.toml"))
            .env("KYBER_MATRIX_SECRETS", self.path("matrix"))
            .env("KYBER_SYNAPSE_LOCAL", &self.url)
            .env("KYBER_LLM_URL", format!("{}/v1", self.url))
            .env_remove("KYBER_LLM_MODEL")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?} failed: {stderr}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn log(&self) -> Vec<Value> {
        let text = fs::read_to_string(self.path("routing/decisions.jsonl")).unwrap();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

fn lines(p: &Path) -> Vec<Value> {
    fs::read_to_string(p)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn flow() {
    let env = Env::new();
    assert!(env.run(&["harvest"]).contains("added 2 messages"));
    assert!(env.run(&["harvest"]).contains("added 0 messages")); // second run adds nothing
    let rows = env.log();
    let got: Vec<(&str, &str, &str)> = rows
        .iter()
        .map(|r| {
            (
                r["id"].as_str().unwrap(),
                r["bot"].as_str().unwrap(),
                r["source"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(got, [("$1", "scout", "matrix-dm"), ("$3", "bench", "matrix-mention")]);
    assert_eq!(rows[1]["text"], "replay yesterday's bag");
    assert_eq!(rows[0]["ts"], "1970-01-01T00:00:01+00:00");
    let mode = fs::metadata(env.path("routing/decisions.jsonl"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let rid = env.run(&[
        "add",
        "summarize the new SLAM paper",
        "--bot",
        "scout",
        "--heavy",
        "yes",
    ]);
    assert!(rid.trim().starts_with("manual-"));
    env.run(&["label", "$3", "--heavy", "no"]);
    assert!(env.run(&["route", "any good papers?"]).contains(r#""bot":"scout""#));
    assert!(env.run(&["eval"]).contains("bot: 3/3 right (100%)"));
    assert_eq!(env.log()[0]["router"]["model"], "fake");
    assert!(env.run(&["stats"]).contains("needs"));

    let out = env.path("export");
    let o = out.to_str().unwrap();
    assert!(
        env.run(&["export", "--out", o, "--eval-frac", "0"])
            .contains("1 with unknown heavy")
    );
    let ex = lines(&out.join("train.jsonl"));
    assert_eq!(ex.len(), 3);
    let last: Value = serde_json::from_str(ex[2]["messages"][2]["content"].as_str().unwrap()).unwrap();
    assert_eq!(last, json!({"bot": "scout", "heavy": true}));
    assert!(
        ex[0]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .contains("rosbag replays")
    );
    assert!(!ex[0]["messages"][0]["content"].as_str().unwrap().contains("- lab:"));
    env.run(&["export", "--out", o, "--heavy-unknown", "skip", "--eval-frac", "0"]);
    assert_eq!(lines(&out.join("train.jsonl")).len(), 2);
}

#[test]
fn unknown_bot_is_refused() {
    let env = Env::new();
    let out = Command::new(env!("CARGO_BIN_EXE_kyber-route"))
        .args(["add", "hi", "--bot", "lab"])
        .env("KYBER_ROUTING_DIR", env.path("routing"))
        .env("KYBER_BOTS_TOML", env.path("bots.toml"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown bot lab; one of bench, scout"));
}

#[test]
fn parse_answer_cases() {
    let bots: Bots = [("scout".into(), String::new()), ("bench".into(), String::new())].into();
    let g = |bot: Option<&str>, heavy| Guess {
        bot: bot.map(String::from),
        heavy,
        model: None,
    };
    assert_eq!(
        parse_answer(r#"{"bot": "scout", "heavy": true}"#, &bots),
        g(Some("scout"), Some(true))
    );
    assert_eq!(parse_answer(r#"{"bot": "nobody"}"#, &bots), g(None, None));
    assert_eq!(parse_answer("no json", &bots), g(None, None));
}

#[test]
fn split_is_stable() {
    assert_eq!(split_of("$abc", 0.5), split_of("$abc", 0.5));
    assert_eq!(split_of("$abc", 0.0), "train");
    assert_eq!(split_of("$abc", 1.01), "eval");
}
