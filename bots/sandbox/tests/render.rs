use std::path::Path;
use std::process::Command;

use kyber_sandbox::{Config, expand, load, parse, resolve, to_yaml};
use toml::Value;

const MINI: &str = r#"
[paths]
data = "~/d"
[defaults]
backend = "docker"
docker_network = false
container_memory = 1024
[bots.a]
mounts = ["data:/data:ro"]
gpu = true
docker_extra_args = ["--shm-size=1g"]
[bots.b]
docker_network = true
"#;

fn get<'a>(t: &'a [(String, Value)], k: &str) -> Option<&'a Value> {
    t.iter().find(|(key, _)| key == k).map(|(_, v)| v)
}

fn strs(v: Option<&Value>) -> Vec<String> {
    v.unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

fn repo() -> Config {
    load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("sandboxes.toml")).unwrap()
}

#[test]
fn repo_file() {
    let c = repo();
    for bot in c.bots.keys() {
        let t = resolve(&c, bot).unwrap();
        assert_eq!(get(&t, "backend").unwrap().as_str(), Some("docker"));
    }
    let r = resolve(&c, "reporter").unwrap();
    assert_eq!(get(&r, "docker_network"), Some(&Value::Boolean(false)));
    assert!(
        strs(get(&r, "docker_volumes"))
            .iter()
            .any(|v| v.ends_with(":/repos:ro"))
    );
}

#[test]
fn defaults_mounts_gpu() {
    let c = parse(MINI).unwrap();
    let a = resolve(&c, "a").unwrap();
    assert_eq!(
        strs(get(&a, "docker_volumes")),
        vec![format!("{}:/data:ro", expand("~/d").display())]
    );
    assert_eq!(strs(get(&a, "docker_extra_args")), vec!["--shm-size=1g", "--gpus=all"]);
    assert!(get(&a, "gpu").is_none() && get(&a, "mounts").is_none());
    let b = resolve(&c, "b").unwrap();
    assert_eq!(get(&b, "docker_network"), Some(&Value::Boolean(true)));
    assert_eq!(get(&b, "container_memory"), Some(&Value::Integer(1024)));
    assert!(get(&b, "docker_volumes").is_none());
    // defaults keep their place; the bot's override doesn't move a key
    let keys: Vec<&str> = b.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, vec!["backend", "docker_network", "container_memory"]);
}

#[test]
fn rejects() {
    for bad in [
        r#"mounts = ["nope:/x"]"#,
        r#"mounts = ["data:rel"]"#,
        r#"mounts = ["data:/x:wx"]"#,
        r#"mounts = ["data"]"#,
        r#"docker_extra_args = ["--privileged"]"#,
        r#"docker_extra_args = ["--network=host"]"#,
        r#"gpu = "yes""#,
        r#"mounts = "data:/x""#,
    ] {
        let c = parse(&format!("{MINI}[bots.c]\n{bad}\n")).unwrap();
        assert!(resolve(&c, "c").is_err(), "{bad} should be refused");
    }
    assert!(resolve(&parse(MINI).unwrap(), "zzz").is_err());
    assert!(parse("[bot.a]\n").is_err(), "typo'd top-level table");
    assert!(parse("[paths]\nx = 1\n").is_err());
}

#[test]
fn yaml_and_cli() {
    let y = to_yaml("a", &resolve(&parse(MINI).unwrap(), "a").unwrap()).unwrap();
    assert!(y.contains("  docker_volumes: [\""), "{y}");
    assert!(y.contains("  docker_network: false\n"));
    assert!(
        y.contains("  docker_extra_args: [\"--shm-size=1g\", \"--gpus=all\"]\n"),
        "{y}"
    );

    let dir = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kyber-sandbox"))
        .arg("--out")
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(dir.path().join("bench.yaml").exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), repo().bots.len());
    assert_eq!(repo().bots.len(), 8);

    let one = Command::new(env!("CARGO_BIN_EXE_kyber-sandbox"))
        .args(["--print", "nobody"])
        .output()
        .unwrap();
    assert!(!one.status.success());
}
