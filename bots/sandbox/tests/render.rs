use std::path::Path;
use std::process::Command;

use kyber_sandbox::{Config, check_all, expand, load, parse, resolve, to_yaml, warnings};
use toml::Value;

const MINI: &str = r#"
[paths]
data = "~/d"
[defaults]
backend = "docker"
docker_image = "img"
docker_network = false
container_cpu = 1
container_memory = 1024
[bots.a]
mounts = ["data:/data"]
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
    assert_eq!(
        strs(get(&a, "docker_extra_args")),
        vec!["--shm-size=1g", "--gpus=all", "--pids-limit=512"]
    );
    assert!(get(&a, "gpu").is_none() && get(&a, "mounts").is_none());
    let b = resolve(&c, "b").unwrap();
    assert_eq!(get(&b, "docker_network"), Some(&Value::Boolean(true)));
    assert_eq!(get(&b, "container_memory"), Some(&Value::Integer(1024)));
    assert!(get(&b, "docker_volumes").is_none());
    // defaults keep their place; the bot's override doesn't move a key
    let keys: Vec<&str> = b.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        vec![
            "backend",
            "docker_image",
            "docker_network",
            "container_cpu",
            "container_memory",
            "docker_extra_args"
        ]
    );
}

#[test]
fn rejects() {
    for bad in [
        r#"mounts = ["nope:/x"]"#,
        r#"mounts = ["data:rel"]"#,
        r#"mounts = ["data:/x:wx"]"#,
        r#"mounts = ["data"]"#,
        r#"gpu = "yes""#,
        r#"mounts = "data:/x""#,
        // escaping the container
        r#"backend = "local""#,
        r#"docker_mount_cwd_to_workspace = true"#,
        r#"docker_volumes = ["/:/host"]"#,
        r#"docker_extra_args = ["--privileged"]"#,
        r#"docker_extra_args = ["--network=host"]"#,
        r#"docker_extra_args = ["--net=host"]"#,
        r#"docker_extra_args = ["-v", "/:/host"]"#,
        r#"docker_extra_args = ["--security-opt=seccomp=unconfined"]"#,
        r#"docker_extra_args = ["--device=/dev/mem"]"#,
        r#"docker_extra_args = ["--userns=host"]"#,
        r#"docker_extra_args = ["--shm-size"]"#,
        r#"docker_extra_args = ["--shm-size", "1g"]"#,
        r#"bakend = "docker""#,
        r#"container_memory = 0"#,
        r#"pids_limit = 0"#,
        // reaching other bots or secrets
        r#"docker_extra_args = ["--volumes-from=hermes-scout"]"#,
        r#"docker_extra_args = ["--network=container:hermes-scout"]"#,
        r#"docker_forward_env = ["OPENAI_API_KEY"]"#,
        r#"docker_forward_env = ["MATRIX_TOKEN"]"#,
        r#"mounts = ["data:/root"]"#,
        r#"mounts = ["data:/workspace"]"#,
        r#"mounts = ["data:/etc/x"]"#,
        r#"mounts = ["data:/x/../root"]"#,
    ] {
        let c = parse(&format!("{MINI}[bots.c]\n{bad}\n")).unwrap();
        assert!(resolve(&c, "c").is_err(), "{bad} should be refused");
    }
    assert!(resolve(&parse(MINI).unwrap(), "zzz").is_err());
    assert!(parse("[bot.a]\n").is_err(), "typo'd top-level table");
    assert!(parse("[paths]\nx = 1\n").is_err());
}

#[test]
fn sensitive_host_folders() {
    for host in [
        "~",
        "~/.ssh",
        "~/.hermes",
        "~/.hermes/profiles/scout",
        "~/.config",
        "/",
        "/etc",
        "/var/run/docker.sock",
    ] {
        let c = parse(
            &format!("{MINI}[bots.c]\nmounts = [\"bad:/x\"]\n")
                .replace("[paths]\n", &format!("[paths]\nbad = \"{host}\"\n")),
        )
        .unwrap();
        assert!(resolve(&c, "c").is_err(), "{host} should be refused");
    }
}

#[test]
fn one_writer_per_folder() {
    let shared = |a: &str, b: &str| {
        let text = format!("{MINI}[bots.c]\nmounts = [\"{a}\"]\n[bots.d]\nmounts = [\"{b}\"]\n")
            .replace("[paths]\n", "[paths]\nout = \"~/o\"\ninner = \"~/o/sub\"\n");
        check_all(&parse(&text).unwrap())
    };
    assert!(shared("out:/x:rw", "out:/y:rw").is_err(), "two writers");
    assert!(
        shared("out:/x:rw", "out:/y").is_err(),
        "a reader of another bot's output"
    );
    assert!(shared("out:/x:rw", "inner:/y").is_err(), "nested folder counts too");
    assert!(shared("out:/x", "out:/y").is_ok(), "two readers are fine");
    assert!(check_all(&repo()).is_ok());
}

#[test]
fn notes() {
    let w = warnings(&repo());
    assert!(w.iter().any(|n| n.contains("isn't pinned")));
    assert!(w.iter().any(|n| n.starts_with("scout has network access")));
}

#[test]
fn yaml_and_cli() {
    let y = to_yaml("a", &resolve(&parse(MINI).unwrap(), "a").unwrap()).unwrap();
    assert!(y.contains("  docker_volumes: [\""), "{y}");
    assert!(y.contains("  docker_network: false\n"));
    assert!(
        y.contains("  docker_extra_args: [\"--shm-size=1g\", \"--gpus=all\", \"--pids-limit=512\"]\n"),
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
    assert_eq!(repo().bots.len(), 9);

    let one = Command::new(env!("CARGO_BIN_EXE_kyber-sandbox"))
        .args(["--print", "nobody"])
        .output()
        .unwrap();
    assert!(!one.status.success());
}
