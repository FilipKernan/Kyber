//! `kyber-task auto`: a delegate task from brief to pull request without editing a stage file.
//!
//! For each of stages 01 to 03, one Pi instance does the stage and a second, fresh one checks it.
//! The runner fills in what it can work out (triage), runs the usual gates, and leaves the review
//! to the pull request, whose description holds every stage's `out.md` and the checker's verdict.
//! Own-zone and `deep` tasks are refused: those stay manual.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use regex::Regex;

use crate::hook::pre_commit_problems;
use crate::task::{Paths, STAGES, State, advance, brief_facts, checks, git, no_code_changed, pi_command};
use crate::zones::{Zone, load_zones, zone_of};

const AUTO_STAGES: usize = 3;
const REVIEW_GATE: &str = "Reviewed in Zed";

/// One delegate path is `trivial`, several are `standard` (the ICM brief's own rule).
fn fill_triage(paths: &Paths, st: &State) -> Result<()> {
    let f = brief_facts(paths, st)?;
    let valid = ["trivial", "standard", "deep"].contains(&f.triage.as_str());
    if valid || f.paths.is_empty() || f.paths.iter().any(|(_, z)| *z == Zone::Own) {
        return Ok(());
    }
    let triage = if f.paths.len() == 1 { "trivial" } else { "standard" };
    let file = paths.task_dir(&st.id)?.join(STAGES[0]).join("out.md");
    let text = std::fs::read_to_string(&file)?;
    let line = format!("**Triage:** {triage}");
    let re = Regex::new(r"(?m)^\*\*Triage:\*\*.*$").unwrap();
    let text = if re.is_match(&text) {
        re.replace(&text, line.as_str()).into_owned()
    } else {
        format!("{text}\n{line}\n")
    };
    std::fs::write(file, text)?;
    Ok(())
}

/// Stops on work that has to stay manual.
fn refuse_manual_work(paths: &Paths, st: &State) -> Result<()> {
    let zones = load_zones(Path::new(&st.worktree));
    let (triage, own) = if st.stage == STAGES[0] {
        let f = brief_facts(paths, st)?;
        (f.triage, f.paths.iter().any(|(_, z)| *z == Zone::Own))
    } else {
        let own = st.zone != "delegate" || changed(st)?.lines().any(|p| zone_of(&zones, p) == Zone::Own);
        (st.triage.clone(), own)
    };
    if own || triage == "deep" {
        bail!("this task touches Own-zone code or is `deep`: run its stages yourself with `kyber-task pi`");
    }
    Ok(())
}

/// Paths that differ from the base branch, new files included.
fn changed(st: &State) -> Result<String> {
    let wt = Path::new(&st.worktree);
    git(wt, &["add", "--intent-to-add", "--all"])?;
    git(wt, &["diff", "--name-only", &st.base])
}

/// Runs Pi once on the current stage and exits. The checker's output is returned, not shown.
fn run_pi(paths: &Paths, st: &State, runner: &Path, review: Option<&str>) -> Result<String> {
    let mut launch = pi_command(paths, st, runner)?;
    launch.cmd.insert(1, "-p".into());
    if let Some(prompt) = review {
        let message = launch.cmd.pop().expect("the command ends with its message");
        launch.cmd.extend(["--tools".into(), "read,write,edit".into()]);
        let diff = paths.task_dir(&st.id)?.join(&st.stage).join("diff.patch");
        if diff.is_file() {
            launch.cmd.push(format!("@{}", diff.display()));
        }
        launch.cmd.push(format!("{prompt}\n\nThe worker was told: {message}"));
    }
    let out = Command::new(&launch.cmd[0])
        .args(&launch.cmd[1..])
        .envs(launch.env)
        .current_dir(launch.cwd)
        .stdin(Stdio::null())
        .stdout(if review.is_some() {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| format!("couldn't start {}", launch.cmd[0]))?;
    if !out.status.success() {
        bail!("Pi failed on stage {}: is the model server running?", st.stage);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A second, fresh Pi instance reads the stage's result against its contract.
fn check_stage(paths: &Paths, st: &State, runner: &Path, problems: &[String]) -> Result<(bool, String)> {
    let out = paths.task_dir(&st.id)?.join(&st.stage).join("out.md");
    if st.stage != STAGES[0] {
        changed(st)?; // so new files show in the diff
        let diff = git(Path::new(&st.worktree), &["diff", &st.base])?;
        std::fs::write(out.with_file_name("diff.patch"), diff)?;
    }
    let mut prompt = format!(
        "REVIEW stage {} of task {}. Another model did the work; you check it against the stage's CONTEXT.md \
         and the request. If {} is wrong, incomplete or not in its template, fix that file. Change nothing else.",
        st.stage,
        st.id,
        out.display()
    );
    if !problems.is_empty() {
        prompt.push_str(&format!(" The gate reports: {}.", problems.join("; ")));
    }
    prompt.push_str(" End your answer with one line: `VERDICT: PASS`, or `VERDICT: FAIL` and the reason.");
    let answer = run_pi(paths, st, runner, Some(&prompt))?;
    let verdict = answer
        .lines()
        .rev()
        .map(|l| l.trim().trim_matches(['*', '`']))
        .find(|l| l.starts_with("VERDICT:"))
        .unwrap_or("VERDICT: FAIL (the checker gave no verdict)")
        .to_owned();
    Ok((verdict.starts_with("VERDICT: PASS"), verdict))
}

/// Gate problems, minus the review that the pull request takes over.
fn blocking(paths: &Paths, st: &State) -> Result<Vec<String>> {
    Ok(checks(paths, st)?
        .into_iter()
        .filter(|p| !p.starts_with(&format!("tick: {REVIEW_GATE}")))
        .collect())
}

fn run_stage(paths: &Paths, st: &State, runner: &Path) -> Result<String> {
    let tdir = paths.task_dir(&st.id)?;
    let stage = st.stage.as_str();
    // A fresh template each time, so a rerun never builds on a bad attempt.
    std::fs::copy(
        paths.pi_dir.join("icm/template").join(stage).join("out.md"),
        tdir.join(stage).join("out.md"),
    )?;
    println!("stage {stage}: working (nothing shows until the model is done)");
    run_pi(paths, st, runner, None)?;
    if stage == STAGES[0] {
        fill_triage(paths, st)?;
        refuse_manual_work(paths, st)?;
    }
    // Nothing for a checker to judge, and its PASS would only mislead.
    if stage == "03_impl"
        && let Some(problem) = no_code_changed(st)?
    {
        bail!(
            "stage {stage} did not pass:\n  - {problem}\nRun `kyber-task auto {}` to try the stage again.",
            st.id
        );
    }
    println!("stage {stage}: checking");
    let (passed, verdict) = check_stage(paths, st, runner, &blocking(paths, st)?)?;
    if stage == STAGES[0] {
        fill_triage(paths, st)?; // the checker may have rewritten the brief
    }
    refuse_manual_work(paths, st)?;
    let mut problems = blocking(paths, st)?;
    if !passed {
        problems.push(verdict.clone());
    }
    if !problems.is_empty() {
        bail!(
            "stage {stage} did not pass:\n  - {}\nIts files are in {}. Run `kyber-task auto {}` to try the stage again.",
            problems.join("\n  - "),
            tdir.join(stage).display(),
            st.id
        );
    }
    std::fs::write(tdir.join(stage).join("verdict.txt"), format!("{verdict}\n"))?;
    if stage == "02_scaffold" {
        let ctx = tdir.join(stage).join("CONTEXT.md");
        let text = std::fs::read_to_string(&ctx)?.replace(
            &format!("- [ ] {REVIEW_GATE}"),
            &format!("- [x] (left to the pull request) {REVIEW_GATE}"),
        );
        std::fs::write(ctx, text)?;
    }
    Ok(verdict)
}

fn description(paths: &Paths, st: &State) -> Result<String> {
    let tdir = paths.task_dir(&st.id)?;
    let mut body = format!(
        "Written by a local model through `kyber-task auto {}` (triage `{}`). **Nobody has reviewed it.**\n\
         A second model instance checked each stage; treat its verdict as a hint, not a review.\n",
        st.id, st.triage
    );
    if st.test_cmd.is_empty() {
        body.push_str("\nNo test command was set, so nothing was run.\n");
    } else {
        body.push_str(&format!("\nTest command, passed: `{}`\n", st.test_cmd));
    }
    for stage in &STAGES[..AUTO_STAGES] {
        let read = |f: &str| std::fs::read_to_string(tdir.join(stage).join(f)).unwrap_or_default();
        body.push_str(&format!(
            "\n## {stage}\n\n{}\n\nChecker: {}\n",
            read("out.md").trim(),
            read("verdict.txt").trim()
        ));
    }
    Ok(body)
}

/// Commits what the agent left, pushes the branch and opens the pull request.
fn publish(paths: &Paths, st: &State) -> Result<()> {
    let wt = Path::new(&st.worktree);
    let body = paths.task_dir(&st.id)?.join("pr.md");
    std::fs::write(&body, description(paths, st)?)?;
    git(wt, &["add", "--all"])?;
    let problems = pre_commit_problems(wt, "03_impl", false)?;
    if !problems.is_empty() {
        bail!("not committing: {}", problems.join("; "));
    }
    if !git(wt, &["diff", "--cached", "--name-only"])?.is_empty() {
        git(
            wt,
            &["commit", "-qm", &format!("{} (task {}, local model)", st.title, st.id)],
        )?;
    }
    if git(wt, &["diff", "--name-only", &format!("{}...HEAD", st.base)])?.is_empty() {
        bail!("no code changed, so there is nothing to open a pull request for");
    }
    if git(wt, &["remote"])?.lines().all(|r| r != "origin") {
        println!("no `origin` remote: the description is in {}", body.display());
        return Ok(());
    }
    git(wt, &["push", "-q", "-u", "origin", &st.branch])?;
    let gh = Command::new("gh")
        .args([
            "pr",
            "create",
            "--base",
            &st.base,
            "--head",
            &st.branch,
            "--title",
            &st.title,
            "--body-file",
        ])
        .arg(&body)
        .current_dir(wt)
        .status();
    if !gh.is_ok_and(|s| s.success()) {
        bail!(
            "pushed {}, but `gh pr create` failed. Open the pull request yourself; its description is in {}",
            st.branch,
            body.display()
        );
    }
    Ok(())
}

/// Takes task `st` through stages 01 to 03 and opens its pull request. Safe to rerun.
pub fn auto(paths: &Paths, mut st: State, runner: &Path) -> Result<()> {
    if st.stage == "done" {
        bail!("task is done");
    }
    while STAGES[..AUTO_STAGES].contains(&st.stage.as_str()) {
        let verdict = run_stage(paths, &st, runner)?;
        println!("stage {}: passed. {verdict}", st.stage);
        st = advance(paths, st)?;
    }
    publish(paths, &st)
}
