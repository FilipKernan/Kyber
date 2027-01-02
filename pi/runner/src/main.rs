//! kyber-task: one ICM task folder and one git worktree per code change.
//!
//!   kyber-task new <id> "<title>" "<request>" --repo ~/code/robot [--base main] [--test "colcon test"]
//!   kyber-task list                 the queue: every task, its stage and what it waits on
//!   kyber-task show <id>            state and gate checks for the current stage
//!   kyber-task check <id>           gate checks only (exit 1 if any fail)
//!   kyber-task advance <id>         pass the gate: copy outputs forward, move to the next stage
//!   kyber-task pi <id> [--dry-run]  start Pi on the current stage, in the worktree, with the zone gate
//!   kyber-task auto <id>            delegate work: stages 01 to 03, checked, then a pull request
//!   kyber-task pre-commit           the git hook's check for agent commits
//!
//! Folders (override with env):
//!   KYBER_TASKS_DIR      ~/kyber/tasks/task-<id>/      CONTEXT.md, 01_brief/ … 05_merge/, state.json
//!   KYBER_WORKTREES_DIR  ~/kyber/worktrees/task-<id>/  the git worktree, branch kyber/task-<id>

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use kyber_task::auto::auto;
use kyber_task::hook::pre_commit_problems;
use kyber_task::task::{NewTask, Paths, PiLaunch, advance, checks, create, pi_command, show_cmd, waits_on};

#[derive(Parser)]
#[command(about = "Kyber task runner: one ICM task folder and one git worktree per code change")]
struct Args {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Make the task folder and its worktree
    New {
        id: String,
        title: String,
        request: String,
        #[arg(long)]
        repo: PathBuf,
        #[arg(long, default_value = "main")]
        base: String,
        /// Test command run in the worktree at the 03 gate
        #[arg(long, default_value = "")]
        test: String,
        #[arg(long, default_value = "kyber-daily")]
        model: String,
    },
    /// Every task, its stage and what it waits on
    List,
    /// State and gate checks for the current stage
    Show { id: String },
    /// Gate checks only (exit 1 if any fail)
    Check { id: String },
    /// Pass the gate and move to the next stage
    Advance { id: String },
    /// Start Pi on the current stage, in the worktree, with the zone gate
    Pi {
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Delegate work only: run stages 01 to 03, have a second model check each, open the pull request
    Auto { id: String },
    /// Check staged changes of an agent commit (run by pi/hooks/pre-commit)
    PreCommit,
}

/// Prints the gate's state; false when it's shut.
fn report(paths: &Paths, id: &str, quiet_ok: bool) -> Result<bool> {
    let st = paths.load(id)?;
    let problems = checks(paths, &st)?;
    if problems.is_empty() {
        if !quiet_ok {
            println!("gate for {} is open", st.stage);
        }
        return Ok(true);
    }
    println!("gate for {} is shut:", st.stage);
    for p in problems {
        println!("  - {p}");
    }
    Ok(false)
}

fn list(paths: &Paths) -> Result<()> {
    let header = ["id", "title", "stage", "triage", "waits on"].map(String::from);
    let rows: Vec<[String; 5]> = paths
        .all()?
        .into_iter()
        .map(|st| {
            [
                st.id.clone(),
                st.title.chars().take(40).collect(),
                st.stage.clone(),
                if st.triage.is_empty() {
                    "-".into()
                } else {
                    st.triage.clone()
                },
                waits_on(&st.stage).into(),
            ]
        })
        .collect();
    if rows.is_empty() {
        println!("no tasks in {}", paths.tasks.display());
        return Ok(());
    }
    let all: Vec<&[String; 5]> = std::iter::once(&header).chain(&rows).collect();
    let w: Vec<usize> = (0..5)
        .map(|i| all.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    for r in all {
        let line: Vec<String> = r
            .iter()
            .enumerate()
            .map(|(i, c)| format!("{c:<width$}", width = w[i]))
            .collect();
        println!("{}", line.join("  "));
    }
    Ok(())
}

fn run() -> Result<ExitCode> {
    let paths = Paths::from_env();
    match Args::parse().cmd {
        Cmd::New {
            id,
            title,
            request,
            repo,
            base,
            test,
            model,
        } => {
            let repo = match repo.to_str().and_then(|s| s.strip_prefix("~/")) {
                Some(rest) => std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .unwrap_or_default()
                    .join(rest),
                None => repo,
            };
            let st = create(
                &paths,
                &NewTask {
                    id: &id,
                    title: &title,
                    request: &request,
                    repo: &repo,
                    base: &base,
                    test: &test,
                    model: &model,
                },
            )?;
            println!(
                "task {id}: {}\nworktree: {} ({} from {base})",
                paths.task_dir(&id)?.display(),
                st.worktree,
                st.branch
            );
        }
        Cmd::List => list(&paths)?,
        Cmd::Show { id } => {
            let st = paths.load(&id)?;
            let dash = |s: &str| if s.is_empty() { "-".to_owned() } else { s.to_owned() };
            println!(
                "task {}: {}\n  stage {}  triage {}  zone {}\n  worktree {}",
                st.id,
                st.title,
                st.stage,
                dash(&st.triage),
                dash(&st.zone),
                st.worktree
            );
            if !report(&paths, &id, false)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Cmd::Check { id } => {
            if !report(&paths, &id, false)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        Cmd::Advance { id } => {
            let st = paths.load(&id)?;
            if st.stage == "done" {
                bail!("task is done");
            }
            if !report(&paths, &id, true)? {
                return Ok(ExitCode::FAILURE);
            }
            let cur = st.stage.clone();
            let st = advance(&paths, st)?;
            println!("task {}: {cur} -> {}", st.id, st.stage);
        }
        Cmd::Pi { id, dry_run } => {
            let st = paths.load(&id)?;
            if st.stage == "done" {
                bail!("task is done");
            }
            let me = std::env::current_exe()?;
            let PiLaunch { cmd, env, cwd } = pi_command(&paths, &st, &me)?;
            let vars: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
            println!("cd {} && {} {}", cwd.display(), vars.join(" "), show_cmd(&cmd));
            if !dry_run {
                let err = Command::new(&cmd[0]).args(&cmd[1..]).envs(env).current_dir(cwd).exec();
                bail!("couldn't start {}: {err}", cmd[0]);
            }
        }
        Cmd::Auto { id } => {
            let st = paths.load(&id)?;
            auto(&paths, st, &std::env::current_exe()?)?;
        }
        Cmd::PreCommit => {
            if std::env::var("KYBER_AGENT").as_deref() != Ok("1") {
                return Ok(ExitCode::SUCCESS); // your own commits pass straight through
            }
            let stage = std::env::var("KYBER_STAGE").unwrap_or_default();
            let spec_ok = std::env::var("KYBER_SPEC_APPROVED").as_deref() == Ok("1");
            let problems = pre_commit_problems(&std::env::current_dir()?, &stage, spec_ok)?;
            if !problems.is_empty() {
                eprintln!("Kyber pre-commit: agent commit blocked");
                for p in problems {
                    eprintln!("  - {p}");
                }
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}
