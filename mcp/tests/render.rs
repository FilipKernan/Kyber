use std::path::Path;
use std::process::Command;

use kyber_mcp::envfile::merge_env;
use kyber_mcp::matrix::{Backend, Matrix};
use kyber_mcp::render::{docker_setup, hermes_snippet};

const MINI: &str = r#"
[gateway]
backend = "metamcp"
[servers.web]
url = "http://web:1/mcp"
host_url = "http://127.0.0.1:1/mcp"
[servers.later]
status = "later"
[bots.a]
profile = "agent-a"
tools = ["web:read", "later:*"]
ask = ["web:write"]
[bots.b]
tools = ["later:*"]
"#;

#[test]
fn repo_matrix_loads() {
    let m = Matrix::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tools.toml")).unwrap();
    let names: Vec<String> = m.endpoints().into_iter().map(|e| e.name).collect();
    assert!(names.contains(&"kyber-scout".to_string()));
    assert!(!names.contains(&"kyber-bench".to_string()));
}

#[test]
fn later_servers_dropped_and_ports_stable() {
    let eps = Matrix::parse(MINI).unwrap().endpoints();
    let got: Vec<(&str, u16)> = eps.iter().map(|e| (e.name.as_str(), e.port)).collect();
    assert_eq!(got, [("kyber-a", 8811), ("kyber-a-ask", 8812)]);
    assert_eq!(eps[0].tools.len(), 1);
    assert_eq!(eps[0].tools[0].to_string(), "web:read");
}

#[test]
fn bad_matrices_rejected() {
    let bad = [
        MINI.replace(r#""web:read""#, r#""nope:read""#), // unknown server
        MINI.replace(r#"ask = ["web:write"]"#, r#"ask = ["web:read"]"#), // in both tiers
        MINI.replace(r#""web:read""#, r#""webread""#),   // not server:tool
        MINI.replace(r#""web:read""#, r#""web:""#),      // empty tool
        MINI.replace("profile =", "profiel ="),          // typo in a key
        MINI.replace(r#"url = "http://web:1/mcp""#, ""), // ready server, no url
        MINI.replace(r#"backend = "metamcp""#, r#"backend = "nope""#),
    ];
    for text in bad {
        assert!(Matrix::parse(&text).is_err(), "should fail:\n{text}");
    }
}

#[test]
fn hermes_snippet_tiers() {
    let m = Matrix::parse(MINI).unwrap();
    let meta = hermes_snippet(&m, Backend::Metamcp, "a").unwrap();
    assert!(meta.contains(r#"url: "http://127.0.0.1:12008/metamcp/kyber-a/mcp""#));
    assert!(meta.contains(r#"include: ["web__read"]"#));
    assert!(meta.contains("trust: untrusted"));
    assert!(meta.contains(r#""Bearer ${KYBER_MCP_ASK_KEY}""#));
    let dock = hermes_snippet(&m, Backend::Docker, "a").unwrap();
    assert!(dock.contains(r#"url: "http://127.0.0.1:8812/mcp""#));
    assert!(dock.contains(r#"include: ["write"]"#));
    assert!(hermes_snippet(&m, Backend::Docker, "b").is_none());
}

#[test]
fn docker_setup_uses_host_url() {
    let f = docker_setup(&Matrix::parse(MINI).unwrap());
    assert!(f.entries["web"].contains(r#"url: "http://127.0.0.1:1/mcp""#));
    assert!(f.setup_sh.contains("--enable web.read"));
    assert!(f.run_sh.contains("--profile kyber-a-ask"));
    assert!(f.run_sh.contains("--port 8812"));
    assert!(f.run_sh.contains(r#""$KYBER_MCP" token kyber-a-ask"#));
}

// The gateway only reads `file://` server entries from under its own catalogs folder.
#[test]
fn docker_setup_puts_server_files_where_the_gateway_reads_them() {
    let f = docker_setup(&Matrix::parse(MINI).unwrap());
    assert!(f.setup_sh.contains(r#"CATALOGS="$HOME/.docker/mcp/catalogs/kyber""#));
    assert!(f.setup_sh.contains(r#"cp servers/*.yaml "$CATALOGS/""#));
    assert!(f.setup_sh.contains(r#"--server "file://$CATALOGS/web.yaml""#));
    assert!(!f.setup_sh.contains("file://./"));
}

// Without --id the gateway slugifies the name (kyber-a -> kyber_a) and the next command can't find it.
#[test]
fn docker_setup_names_the_profile_id() {
    let f = docker_setup(&Matrix::parse(MINI).unwrap());
    assert!(
        f.setup_sh
            .contains("profile create --id kyber-a-ask --name kyber-a-ask ")
    );
}

// With --profile, the gateway refuses --secrets unless the value starts with `docker-desktop:`.
#[test]
fn docker_run_passes_secrets_in_the_form_profiles_allow() {
    let f = docker_setup(&Matrix::parse(MINI).unwrap());
    assert!(f.run_sh.contains(r#"--secrets "docker-desktop:$SECRETS""#));
}

// Kyber's upstreams are plain HTTP on 127.0.0.1, which the gateway refuses unless told.
#[test]
fn docker_run_allows_the_local_http_upstreams() {
    let f = docker_setup(&Matrix::parse(MINI).unwrap());
    assert!(f.run_sh.contains("export DOCKER_MCP_ALLOW_INSECURE_REMOTE_URLS=1"));
}

// On by default in the gateway: tools that let a client add servers and run other tools.
#[test]
fn docker_setup_turns_off_the_gateways_management_tools() {
    let f = docker_setup(&Matrix::parse(MINI).unwrap());
    assert!(f.setup_sh.contains("docker mcp feature disable dynamic-tools"));
}

#[test]
fn merge_env_keeps_other_lines() {
    let values = [
        ("KYBER_MCP_KEY".to_string(), "new".to_string()),
        ("X".to_string(), "2".to_string()),
    ];
    let out = merge_env("A=1\n# KYBER_MCP_KEY=old\nKYBER_MCP_KEY=old\n", &values, "# h");
    assert_eq!(out, "A=1\n# KYBER_MCP_KEY=old\nKYBER_MCP_KEY=new\n\n# h\nX=2\n");
}

#[test]
fn cli_keys_token_and_hermes_env() {
    let d = tempfile::tempdir().unwrap();
    let d = d.path();
    std::fs::write(d.join("tools.toml"), MINI).unwrap();
    std::fs::create_dir_all(d.join("hermes/profiles/agent-a")).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kyber-mcp"))
            .args(args)
            .arg("--config")
            .arg(d.join("tools.toml"))
            .env("HERMES_HOME", d.join("hermes"))
            .env("KYBER_MCP_TOKENS", d.join("tokens.json"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    run(&["--backend", "docker", "--out", d.join("out").to_str().unwrap()]);
    assert!(d.join("out/docker/run.sh").exists());
    run(&["keys"]);
    let tokens: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(d.join("tokens.json")).unwrap()).unwrap();
    assert_eq!(tokens.keys().collect::<Vec<_>>(), ["kyber-a", "kyber-a-ask"]);
    assert_eq!(tokens["kyber-a"].len(), 43);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(d.join("tokens.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(run(&["token", "kyber-a"]).trim(), tokens["kyber-a"]);
    run(&["hermes-env", "--backend", "docker"]);
    let env = std::fs::read_to_string(d.join("hermes/profiles/agent-a/.env")).unwrap();
    assert!(env.contains(&format!("KYBER_MCP_KEY={}", tokens["kyber-a"])));
    assert!(env.contains(&format!("KYBER_MCP_ASK_KEY={}", tokens["kyber-a-ask"])));
}

// Under systemd, one dead gateway has to end the script so the service restarts them all.
#[test]
fn docker_run_exits_when_any_gateway_dies() {
    let f = docker_setup(&Matrix::parse(MINI).unwrap());
    assert!(f.run_sh.ends_with("wait -n || true\nexit 1\n"), "{}", f.run_sh);
}
