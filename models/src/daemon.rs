//! Keeping one proxy running in the background.

use std::fs::{self, File};
use std::net::TcpStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::setup::listed_names;
use crate::{NAMES, Roster};

const STEP: Duration = Duration::from_millis(100);
const SERVICE: &str = "kyber-models.service";

/// `systemctl --user ACTION kyber-models.service`; true if it worked.
fn systemctl(action: &[&str]) -> bool {
    let bin = std::env::var("KYBER_SYSTEMCTL").unwrap_or_else(|_| "systemctl".into());
    Command::new(bin)
        .arg("--user")
        .args(action)
        .arg(SERVICE)
        .status()
        .is_ok_and(|s| s.success())
}

fn service_active() -> bool {
    systemctl(&["is-active", "--quiet"])
}

fn answers(roster: &Roster) -> bool {
    listed_names(&url(roster)).is_ok_and(|names| names == NAMES)
}

pub struct Daemon {
    /// `${XDG_STATE_HOME:-~/.local/state}/kyber`
    pub state: PathBuf,
    pub roster_path: PathBuf,
}

impl Daemon {
    fn pid_file(&self) -> PathBuf {
        self.state.join("models.pid")
    }

    /// The pid of the proxy we started, if it's still running. After a reboot the number may
    /// belong to something else, so the command line is checked too.
    fn running(&self) -> Option<u32> {
        let pid: u32 = fs::read_to_string(self.pid_file()).ok()?.trim().parse().ok()?;
        let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let cmdline = String::from_utf8_lossy(&cmdline);
        (cmdline.contains("kyber-models") && cmdline.split('\0').any(|a| a == "serve")).then_some(pid)
    }

    /// What the running proxy was started from: the roster and the binary.
    fn fingerprint(&self, roster: &str) -> Result<String> {
        let exe = fs::metadata(std::env::current_exe()?)?;
        let built = exe.modified()?.duration_since(UNIX_EPOCH)?.as_nanos();
        Ok(format!("{built} {}\n{roster}", exe.len()))
    }

    /// Start the proxy, or restart it if the roster or the binary changed. Returns what it did.
    pub fn start(&self, roster: &Roster, roster_text: &str) -> Result<&'static str> {
        fs::create_dir_all(&self.state)?;
        if service_active() {
            // Restarted every time, so it serves the current roster and binary.
            if !systemctl(&["restart"]) {
                bail!("couldn't restart {SERVICE}; see journalctl --user -u {SERVICE}");
            }
            for _ in 0..100 {
                if answers(roster) {
                    return Ok("restarted the service");
                }
                sleep(STEP);
            }
            bail!("{SERVICE} didn't answer; see journalctl --user -u {SERVICE}");
        }
        let want = self.fingerprint(roster_text)?;
        let have = self.state.join("models.roster");
        if self.running().is_some() && fs::read_to_string(&have).ok().as_deref() == Some(&want) {
            return Ok("already running");
        }
        let restarted = self.stop()?;
        if TcpStream::connect(&roster.listen).is_ok() {
            bail!(
                "{} is in use by something kyber-models didn't start; stop it or change `listen` in roster.yaml",
                roster.listen
            );
        }
        let log_path = self.state.join("models.log");
        let log = File::create(&log_path)?;
        let mut child = Command::new(std::env::current_exe()?)
            .arg("serve")
            .env("KYBER_ROSTER", &self.roster_path)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0) // outlives this command and its terminal's Ctrl-C
            .spawn()
            .context("starting the proxy")?;
        fs::write(self.pid_file(), child.id().to_string())?;
        for _ in 0..100 {
            if let Some(status) = child.try_wait()? {
                bail!("the proxy exited ({status}):\n{}", tail(&log_path));
            }
            if answers(roster) {
                fs::write(have, want)?;
                return Ok(if restarted { "restarted" } else { "started" });
            }
            sleep(STEP);
        }
        bail!("the proxy didn't answer:\n{}", tail(&log_path))
    }

    /// Stop the proxy we started. Returns whether there was one.
    pub fn stop(&self) -> Result<bool> {
        if service_active() {
            if !systemctl(&["stop"]) {
                bail!("couldn't stop {SERVICE}");
            }
            return Ok(true);
        }
        let Some(pid) = self.running() else {
            return Ok(false);
        };
        Command::new("kill").arg(pid.to_string()).status().context("kill")?;
        for _ in 0..100 {
            if exited(pid) {
                let _ = fs::remove_file(self.pid_file());
                return Ok(true);
            }
            sleep(STEP);
        }
        bail!("the proxy (pid {pid}) didn't stop")
    }
}

/// Gone, or a zombie: either way its socket is closed. (The command line empties before that.)
fn exited(pid: u32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('Z')),
        Err(_) => true,
    }
}

pub fn url(roster: &Roster) -> String {
    format!("http://{}/v1", roster.listen)
}

fn tail(log: &Path) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(5)..].join("\n")
}
