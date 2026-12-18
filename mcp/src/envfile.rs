//! Write keys into a Hermes `.env` without disturbing the lines around them.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Replace `KEY=...` lines for the given keys (commented lines are left alone), and
/// append the keys that weren't there under `header`.
pub fn merge_env(text: &str, values: &[(String, String)], header: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for line in text.lines() {
        let key = line.split('=').next().unwrap_or("").trim();
        match values.iter().find(|(k, _)| k == key) {
            Some((k, v)) if !line.trim_start().starts_with('#') => {
                lines.push(format!("{k}={v}"));
                seen.push(k);
            }
            _ => lines.push(line.to_string()),
        }
    }
    let missing: Vec<_> = values.iter().filter(|(k, _)| !seen.contains(&k.as_str())).collect();
    if !missing.is_empty() {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(header.to_string());
        lines.extend(missing.iter().map(|(k, v)| format!("{k}={v}")));
    }
    lines.join("\n") + "\n"
}

/// `~/.hermes/.env` for the default agent, `~/.hermes/profiles/<name>/.env` otherwise.
pub fn agent_env_path(hermes_home: &Path, profile: &str) -> PathBuf {
    if profile == "default" {
        hermes_home.join(".env")
    } else {
        hermes_home.join("profiles").join(profile).join(".env")
    }
}

/// Write a file readable by its owner only (0600), creating parent folders.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(0o600);
        let mut f = opts.open(path).with_context(|| format!("writing {}", path.display()))?;
        f.write_all(text.as_bytes())?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let mut f = opts.open(path).with_context(|| format!("writing {}", path.display()))?;
        f.write_all(text.as_bytes())?;
    }
    Ok(())
}
