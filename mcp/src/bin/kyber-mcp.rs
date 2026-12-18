//! Render Kyber's MCP tool matrix (tools.toml) for the chosen gateway backend.
//!
//!   kyber-mcp                       write everything under mcp/out/ (gitignored)
//!   kyber-mcp --backend docker
//!   kyber-mcp keys                  docker backend: one random token per endpoint
//!   kyber-mcp token <endpoint>      print one endpoint's token (run.sh uses this)
//!   kyber-mcp hermes-env            write each bot's gateway key(s) into its Hermes .env
//!
//! Output:
//!   out/hermes/<bot>.yaml     `mcp_servers:` block to paste into the bot's config.yaml
//!   out/metamcp/SETUP.md      namespaces + endpoints to create in the MetaMCP UI
//!   out/docker/servers/*.yaml server entries;  out/docker/setup.sh  profiles + tool allowlists
//!   out/docker/run.sh         one `docker mcp gateway run` per endpoint

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine;
use clap::{Parser, Subcommand};

use kyber_mcp::envfile::{agent_env_path, merge_env, write_private};
use kyber_mcp::matrix::{Backend, Matrix};
use kyber_mcp::render::{docker_setup, hermes_snippet, metamcp_setup};

const CRATE_DIR: &str = env!("CARGO_MANIFEST_DIR");

#[derive(Parser)]
#[command(version, about = "Render Kyber's MCP tool matrix for the gateway and Hermes")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// The tool matrix.
    #[arg(long, global = true, default_value_os_t = Path::new(CRATE_DIR).join("tools.toml"))]
    config: PathBuf,
    /// Overrides `gateway.backend` in the matrix.
    #[arg(long, global = true)]
    backend: Option<Backend>,
    /// Output folder for `render`.
    #[arg(long, global = true, default_value_os_t = Path::new(CRATE_DIR).join("out"))]
    out: PathBuf,
    /// Docker backend tokens, one per endpoint.
    #[arg(long, global = true, env = "KYBER_MCP_TOKENS")]
    tokens: Option<PathBuf>,
    /// Hermes home folder.
    #[arg(long, global = true, env = "HERMES_HOME")]
    hermes_home: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Write the gateway setup and the Hermes snippets (the default).
    Render,
    /// Docker backend: make a random token for each endpoint that lacks one.
    Keys,
    /// Print one endpoint's token.
    Token { endpoint: String },
    /// Write each bot's gateway key(s) into its Hermes .env.
    HermesEnv {
        /// File holding the MetaMCP API key (metamcp backend).
        #[arg(long)]
        metamcp_key_file: Option<PathBuf>,
    },
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn read_tokens(path: &Path) -> Result<BTreeMap<String, String>> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let text = std::fs::read_to_string(path)?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

fn write_file(path: &Path, text: &str, executable: bool) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = executable;
    Ok(())
}

fn render(m: &Matrix, backend: Backend, out: &Path) -> Result<()> {
    std::fs::create_dir_all(out.join("hermes"))?;
    let mut skipped = Vec::new();
    for bot in m.bots.keys() {
        match hermes_snippet(m, backend, bot) {
            Some(snip) => write_file(&out.join("hermes").join(format!("{bot}.yaml")), &snip, false)?,
            None => skipped.push(bot.as_str()),
        }
    }
    match backend {
        Backend::Metamcp => {
            std::fs::create_dir_all(out.join("metamcp"))?;
            write_file(&out.join("metamcp/SETUP.md"), &metamcp_setup(m), false)?;
        }
        Backend::Docker => {
            let files = docker_setup(m);
            std::fs::create_dir_all(out.join("docker/servers"))?;
            for (name, text) in &files.entries {
                write_file(&out.join(format!("docker/servers/{name}.yaml")), text, false)?;
            }
            write_file(&out.join("docker/setup.sh"), &files.setup_sh, true)?;
            write_file(&out.join("docker/run.sh"), &files.run_sh, true)?;
        }
    }
    println!("rendered {backend} backend into {}", out.display());
    if !skipped.is_empty() {
        println!("  no ready MCP tools yet: {}", skipped.join(", "));
    }
    let later = m.later_servers();
    if !later.is_empty() {
        println!("  servers waiting on later steps: {}", later.join(", "));
    }
    Ok(())
}

fn new_token() -> Result<String> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

fn keys(m: &Matrix, path: &Path) -> Result<()> {
    let mut tokens = read_tokens(path)?;
    let mut made = 0;
    for ep in m.endpoints() {
        if let std::collections::btree_map::Entry::Vacant(slot) = tokens.entry(ep.name) {
            slot.insert(new_token()?);
            made += 1;
        }
    }
    write_private(path, &(serde_json::to_string_pretty(&tokens)? + "\n"))?;
    println!("{made} new token(s); {} total in {}", tokens.len(), path.display());
    Ok(())
}

fn hermes_env(m: &Matrix, backend: Backend, tokens: &Path, hermes_home: &Path, key: Option<&str>) -> Result<()> {
    let tokens = read_tokens(tokens)?;
    let eps = m.endpoints();
    for bot in m.bots.keys() {
        let mut values: Vec<(String, String)> = Vec::new();
        for ep in eps.iter().filter(|e| &e.bot == bot) {
            let value = match backend {
                Backend::Metamcp => match key {
                    Some(k) => k.to_string(),
                    None => bail!("metamcp backend: pass --metamcp-key-file with the MetaMCP API key"),
                },
                Backend::Docker => match tokens.get(&ep.name) {
                    Some(t) => t.clone(),
                    None => bail!("no token for {}: run `kyber-mcp keys` first", ep.name),
                },
            };
            values.push((m.key_env(ep.tier).to_string(), value));
        }
        if values.is_empty() {
            continue;
        }
        let profile = m.profile_of(bot);
        let path = agent_env_path(hermes_home, profile);
        if !path.parent().is_some_and(Path::exists) {
            println!("  skip {bot}: Hermes agent '{profile}' doesn't exist yet");
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        write_private(
            &path,
            &merge_env(&text, &values, "# --- Kyber MCP gateway (written by kyber-mcp)"),
        )?;
        let names: Vec<&str> = values.iter().map(|(k, _)| k.as_str()).collect();
        println!("  {bot}: {} -> {}", names.join(", "), path.display());
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let m = Matrix::load(&cli.config)?;
    let backend = cli.backend.unwrap_or(m.gateway.backend);
    let tokens = cli
        .tokens
        .clone()
        .unwrap_or_else(|| home().join(".config/kyber/mcp/tokens.json"));
    let hermes_home = cli.hermes_home.clone().unwrap_or_else(|| home().join(".hermes"));
    match cli.command.unwrap_or(Command::Render) {
        Command::Render => render(&m, backend, &cli.out),
        Command::Keys => keys(&m, &tokens),
        Command::Token { endpoint } => match read_tokens(&tokens)?.get(&endpoint) {
            Some(t) => {
                println!("{t}");
                Ok(())
            }
            None => bail!("no token for {endpoint} in {}: run `kyber-mcp keys`", tokens.display()),
        },
        Command::HermesEnv { metamcp_key_file } => {
            let key = match metamcp_key_file {
                Some(p) => Some(std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?),
                None => None,
            };
            hermes_env(&m, backend, &tokens, &hermes_home, key.as_deref().map(str::trim))
        }
    }
}
