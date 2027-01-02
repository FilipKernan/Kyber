//! One ICM task folder and one git worktree per code change, moved through five gated stages.
//!
//! Gates never pass on the agent's word. The runner does the checks it can (zones, `// FB:` left,
//! tests, predictions, quiz) and ticks those boxes itself for delegate work below `deep`. Every
//! other `## Gate` box is yours to tick.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use anyhow::{Context, Result, anyhow, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::zones::{Zone, load_zones, regions, zone_of};

pub const STAGES: [&str; 5] = ["01_brief", "02_scaffold", "03_impl", "04_quiz", "05_merge"];
const OK_WORDS: [&str; 8] = ["yes", "y", "ok", "pass", "passed", "✓", "✅", "x"];

static FB_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(//|#|--|/\*|<!--)\s*FB:").unwrap());
static ID_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]+$").unwrap());
static SEP_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:?-{2,}:?$").unwrap());
static UNTICKED_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^- \[ \] (.+)$").unwrap());
static STAGE_ROW_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\| Current stage \|) [^|]+\|").unwrap());

/// Files a stage gets copied in from earlier stages: (from stage, name it gets here).
pub fn copy_in(stage: &str) -> &'static [(&'static str, &'static str)] {
    match stage {
        "02_scaffold" => &[("01_brief", "brief.md")],
        "03_impl" => &[("01_brief", "brief.md"), ("02_scaffold", "scaffold.md")],
        "04_quiz" => &[("01_brief", "brief.md")],
        "05_merge" => &[
            ("01_brief", "brief.md"),
            ("02_scaffold", "scaffold.md"),
            ("03_impl", "impl.md"),
            ("04_quiz", "quiz.md"),
        ],
        _ => &[],
    }
}

pub fn waits_on(stage: &str) -> &'static str {
    match stage {
        "01_brief" => "brief (Brief bot or you)",
        "02_scaffold" => "Pi scaffold, then your review",
        "03_impl" => "your HUMAN-OWNED code",
        "04_quiz" => "your teach-back",
        "05_merge" => "your merge",
        "done" => "nothing",
        _ => "",
    }
}

/// Where tasks, worktrees and Pi live.
#[derive(Debug, Clone)]
pub struct Paths {
    /// The repo's `pi/` folder: ICM template, zone-gate extension, hooks.
    pub pi_dir: PathBuf,
    pub tasks: PathBuf,
    pub worktrees: PathBuf,
    pub pi_bin: String,
}

impl Paths {
    pub fn from_env() -> Paths {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
        Paths {
            pi_dir: var("KYBER_PI_DIR").unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("..")),
            tasks: var("KYBER_TASKS_DIR").unwrap_or_else(|| home.join("kyber/tasks")),
            worktrees: var("KYBER_WORKTREES_DIR").unwrap_or_else(|| home.join("kyber/worktrees")),
            pi_bin: std::env::var("KYBER_PI_BIN").unwrap_or_else(|_| "pi".into()),
        }
    }

    pub fn task_dir(&self, id: &str) -> Result<PathBuf> {
        check_id(id)?;
        Ok(self.tasks.join(format!("task-{id}")))
    }

    pub fn load(&self, id: &str) -> Result<State> {
        let p = self.task_dir(id)?.join("state.json");
        let text = std::fs::read_to_string(&p)
            .map_err(|_| anyhow!("no task {id} (looked in {})", p.parent().unwrap_or(&p).display()))?;
        serde_json::from_str(&text).with_context(|| format!("reading {}", p.display()))
    }

    pub fn save(&self, st: &State) -> Result<()> {
        let p = self.task_dir(&st.id)?.join("state.json");
        std::fs::write(p, serde_json::to_string_pretty(st)? + "\n")?;
        Ok(())
    }

    /// Every task's state, sorted by folder name.
    pub fn all(&self) -> Result<Vec<State>> {
        let Ok(dir) = std::fs::read_dir(&self.tasks) else {
            return Ok(vec![]);
        };
        let mut paths: Vec<PathBuf> = dir
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("task-"))
            .map(|e| e.path().join("state.json"))
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        paths
            .iter()
            .map(|p| {
                serde_json::from_str(&std::fs::read_to_string(p)?).with_context(|| format!("reading {}", p.display()))
            })
            .collect()
    }
}

pub fn check_id(id: &str) -> Result<()> {
    if !ID_RE.is_match(id) {
        bail!("task id: letters, digits, . _ - only");
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub stage: String,
    pub at: String,
}

/// `state.json`, in a fixed field order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    pub id: String,
    pub title: String,
    pub repo: String,
    pub base: String,
    pub branch: String,
    pub worktree: String,
    pub stage: String,
    #[serde(default)]
    pub triage: String,
    #[serde(default)]
    pub zone: String,
    #[serde(default)]
    pub spec: String,
    #[serde(default)]
    pub spec_approved: bool,
    #[serde(default)]
    pub test_cmd: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub created: String,
    pub history: Vec<HistoryEntry>,
}

pub fn now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

pub fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn read(p: &Path) -> Result<String> {
    std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))
}

/// Replaces `{{KEY}}` in one .md file, or in every .md file under a folder.
pub fn fill(path: &Path, subs: &[(&str, &str)]) -> Result<()> {
    let files = if path.is_dir() {
        md_files(path)?
    } else {
        vec![path.to_path_buf()]
    };
    for p in files {
        let mut s = read(&p)?;
        for (k, v) in subs {
            s = s.replace(&format!("{{{{{k}}}}}"), v);
        }
        std::fs::write(&p, s)?;
    }
    Ok(())
}

fn md_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            out.extend(md_files(&p)?);
        } else if p.extension().is_some_and(|x| x == "md") {
            out.push(p);
        }
    }
    Ok(out)
}

pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let dst = to.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &dst)?;
        } else {
            std::fs::copy(e.path(), dst)?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ parsing out.md

/// The text after `**Name:**` on its line.
pub fn field(text: &str, name: &str) -> String {
    let re = Regex::new(&format!(r"(?m)^\*\*{}:\*\*[ \t]*(.*)$", regex::escape(name))).unwrap();
    re.captures(text).map(|c| c[1].trim().to_owned()).unwrap_or_default()
}

/// Body rows of the first Markdown table, as trimmed cells.
pub fn table_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = vec![];
    let mut started = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('|') {
            let cells: Vec<String> = t.trim_matches('|').split('|').map(|c| c.trim().to_owned()).collect();
            if cells.iter().filter(|c| !c.is_empty()).all(|c| SEP_RE.is_match(c)) {
                started = true;
                continue;
            }
            if started {
                rows.push(cells);
            }
        } else if started {
            break;
        }
    }
    rows.into_iter().filter(|r| r.iter().any(|c| !c.is_empty())).collect()
}

/// Gate boxes not ticked yet in a stage's CONTEXT.md.
pub fn unticked(stage_ctx: &str) -> Vec<String> {
    let gate = stage_ctx.split_once("## Gate").map(|(_, g)| g).unwrap_or("");
    UNTICKED_RE
        .captures_iter(gate)
        .map(|c| c[1].trim().to_owned())
        .collect()
}

// ------------------------------------------------------------------ gates

/// Whether the runner's own checks cover a gate box, so nobody has to tick it by hand.
/// Only for delegate-zone work below `deep`; reviews and quizzes only when it's `trivial`.
fn runner_verifies(st: &State, stage: &str, triage: &str, gate: &str) -> bool {
    let starts = |s: &str| gate.starts_with(s);
    let trivial = triage == "trivial";
    if !trivial && triage != "standard" {
        return false;
    }
    match stage {
        "01_brief" => starts("Every touched path") || starts("Own-zone paths"),
        "02_scaffold" => starts("Every `// FB:`") || (trivial && starts("Reviewed in Zed")),
        "03_impl" => starts("Every experiment") || (!st.test_cmd.is_empty() && starts("Tests pass")),
        "04_quiz" => trivial && starts("Quiz passed or skipped"),
        _ => false,
    }
}

/// The task's triage if it touches nothing in the Own zone, else "".
fn delegate_triage(paths: &Paths, st: &State) -> Result<String> {
    if st.stage == STAGES[0] {
        let f = brief_facts(paths, st)?;
        let delegate = !f.paths.is_empty() && f.paths.iter().all(|(_, z)| *z == Zone::Delegate);
        return Ok(if delegate { f.triage } else { String::new() });
    }
    let zones = load_zones(Path::new(&st.worktree));
    let delegate = st.zone == "delegate" && changed_files(st)?.iter().all(|f| zone_of(&zones, f) == Zone::Delegate);
    Ok(if delegate { st.triage.clone() } else { String::new() })
}

pub struct BriefFacts {
    pub triage: String,
    /// Each path the brief lists, with its real zone from zones.yaml, in brief order.
    pub paths: Vec<(String, Zone)>,
    /// The zone the brief claims for each path ("" when left blank).
    pub claimed: Vec<(String, String)>,
    pub spec: String,
}

fn path_cell(row: &[String]) -> String {
    row.first()
        .map(|c| c.trim_matches(|ch| ch == '`' || ch == ' ').to_owned())
        .unwrap_or_default()
}

pub fn brief_facts(paths: &Paths, st: &State) -> Result<BriefFacts> {
    let out = read(&paths.task_dir(&st.id)?.join("01_brief/out.md"))?;
    let zones = load_zones(Path::new(&st.worktree));
    let mut real: Vec<(String, Zone)> = vec![];
    let mut claimed: Vec<(String, String)> = vec![];
    for row in table_rows(&out) {
        let p = path_cell(&row);
        if p.is_empty() {
            continue;
        }
        let z = zone_of(&zones, &p);
        let c = row.get(1).map(|c| c.to_lowercase()).unwrap_or_default();
        match real.iter_mut().find(|(rp, _)| *rp == p) {
            Some(slot) => slot.1 = z,
            None => real.push((p.clone(), z)),
        }
        match claimed.iter_mut().find(|(cp, _)| *cp == p) {
            Some(slot) => slot.1 = c,
            None => claimed.push((p, c)),
        }
    }
    Ok(BriefFacts {
        triage: field(&out, "Triage").to_lowercase(),
        paths: real,
        claimed,
        spec: field(&out, "Spec"),
    })
}

/// Files the task's branch changed, plus unstaged and untracked ones.
pub fn changed_files(st: &State) -> Result<Vec<String>> {
    let wt = Path::new(&st.worktree);
    let mut files: BTreeSet<String> = BTreeSet::new();
    for args in [
        vec!["diff", "--name-only", &format!("{}...HEAD", st.base)],
        vec!["diff", "--name-only", "HEAD"],
        vec!["ls-files", "--others", "--exclude-standard"],
    ] {
        let a: Vec<&str> = args.iter().map(|s| s.as_ref()).collect();
        files.extend(git(wt, &a)?.split_whitespace().map(String::from));
    }
    Ok(files.into_iter().filter(|f| wt.join(f).is_file()).collect())
}

/// Why an implementation that changed nothing isn't one, or None when the worktree differs from base.
/// Passing tests prove nothing here: they also pass on the untouched code.
pub fn no_code_changed(st: &State) -> Result<Option<String>> {
    let wt = Path::new(&st.worktree);
    // Deletions count, so this asks git rather than using `changed_files`.
    let diff = git(wt, &["diff", "--name-only", &st.base])?;
    let new = git(wt, &["ls-files", "--others", "--exclude-standard"])?;
    if !diff.trim().is_empty() || !new.trim().is_empty() {
        return Ok(None);
    }
    let mut problem = format!("impl: no code changed in {}, whatever the model reported", st.worktree);
    let stray = git(Path::new(&st.repo), &["status", "--porcelain", "--untracked-files=all"])?;
    if !stray.trim().is_empty() {
        let files: Vec<&str> = stray.lines().map(|l| l.get(3..).unwrap_or(l)).collect();
        problem.push_str(&format!(
            ". {} itself has uncommitted changes (did it write there?): {}",
            st.repo,
            files.join(", ")
        ));
    }
    Ok(Some(problem))
}

fn read_lossy(p: &Path) -> String {
    std::fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// Problems that keep the current stage's gate shut. Empty means the gate is open.
pub fn checks(paths: &Paths, st: &State) -> Result<Vec<String>> {
    let stage = st.stage.as_str();
    if stage == "done" {
        return Ok(vec![]);
    }
    let tdir = paths.task_dir(&st.id)?;
    // A box the runner verifies is not asked for; if its check fails, that problem is listed instead.
    let triage = delegate_triage(paths, st)?;
    let mut problems: Vec<String> = unticked(&read(&tdir.join(stage).join("CONTEXT.md"))?)
        .into_iter()
        .filter(|b| !runner_verifies(st, stage, &triage, b))
        .map(|b| format!("tick: {b}"))
        .collect();
    let out = read(&tdir.join(stage).join("out.md"))?;
    let wt = Path::new(&st.worktree);

    match stage {
        "01_brief" => {
            let f = brief_facts(paths, st)?;
            if !["trivial", "standard", "deep"].contains(&f.triage.as_str()) {
                problems.push("brief: set **Triage:** to trivial, standard or deep".into());
            }
            if f.paths.is_empty() {
                problems.push("brief: list the paths this change touches".into());
            }
            for (p, z) in &f.paths {
                let claim = f
                    .claimed
                    .iter()
                    .find(|(cp, _)| cp == p)
                    .map(|(_, c)| c.as_str())
                    .unwrap_or("");
                if !claim.is_empty() && claim != z.as_str() {
                    problems.push(format!("brief: {p} is '{}' in zones.yaml, not '{claim}'", z.as_str()));
                }
            }
            let own: Vec<&str> = f
                .paths
                .iter()
                .filter(|(_, z)| *z == Zone::Own)
                .map(|(p, _)| p.as_str())
                .collect();
            if !own.is_empty() {
                if f.spec.is_empty() || f.spec.to_lowercase().starts_with("n/a") || f.spec.starts_with('(') {
                    problems.push(format!(
                        "zone gate: own paths {own:?} need an approved spec linked in **Spec:**"
                    ));
                }
                if f.triage == "trivial" {
                    problems.push("brief: Own-zone changes can't be triaged trivial".into());
                }
            }
        }
        "02_scaffold" => {
            for rel in changed_files(st)? {
                for (n, line) in read_lossy(&wt.join(&rel)).lines().enumerate() {
                    if FB_RE.is_match(line) {
                        problems.push(format!("scaffold review: unresolved FB at {rel}:{}", n + 1));
                    }
                }
            }
        }
        "03_impl" => {
            problems.extend(no_code_changed(st)?);
            let zones = load_zones(wt);
            for rel in changed_files(st)? {
                if zone_of(&zones, &rel) == Zone::Own {
                    for (label, body) in regions(&read_lossy(&wt.join(&rel))) {
                        let lines: Vec<&str> = body.lines().collect();
                        let inner = if lines.len() > 2 {
                            &lines[1..lines.len() - 1]
                        } else {
                            &[][..]
                        };
                        if inner.iter().all(|l| l.trim().is_empty()) {
                            problems.push(format!("impl: HUMAN-OWNED region '{label}' in {rel} is still empty"));
                        }
                    }
                }
            }
            for r in table_rows(&out) {
                let cell = |i: usize| r.get(i).map(String::as_str).unwrap_or("");
                let (pred, conf, result) = (cell(0), cell(1), cell(2));
                if !result.is_empty() && (pred.is_empty() || conf.is_empty()) {
                    problems.push(format!(
                        "impl: result '{result}' has no prediction and confidence logged"
                    ));
                }
            }
            if !st.test_cmd.is_empty() {
                let t = Command::new("sh")
                    .arg("-c")
                    .arg(&st.test_cmd)
                    .current_dir(wt)
                    .output()?;
                if !t.status.success() {
                    let code = t
                        .status
                        .code()
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "signal".into());
                    problems.push(format!("impl: tests failed ({}, exit {code})", st.test_cmd));
                }
            }
        }
        "04_quiz" => {
            let need = match if st.triage.is_empty() {
                "standard"
            } else {
                st.triage.as_str()
            } {
                "trivial" => 0,
                "deep" => 3,
                _ => 1,
            };
            let rows = table_rows(&out);
            if need == 0 && !out.contains("SKIP: trivial") && rows.is_empty() {
                problems.push("quiz: write SKIP: trivial or answer the quiz".into());
            }
            let ok = rows
                .iter()
                .filter(|r| r.len() >= 3 && OK_WORDS.contains(&r[2].to_lowercase().as_str()))
                .count();
            if ok < need {
                problems.push(format!("quiz: {ok} of {need} required answers marked OK"));
            }
            if need > 0 && field(&out, "In my words").is_empty() {
                problems.push("quiz: write the teach-back under **In my words:**".into());
            }
        }
        "05_merge" => {
            let merged = field(&out, "Merged");
            if merged.is_empty() || merged.starts_with('(') {
                problems.push("merge: record the merge commit under **Merged:**".into());
            }
            let ancestor = Command::new("git")
                .arg("-C")
                .arg(&st.repo)
                .args(["merge-base", "--is-ancestor", &st.branch, &st.base])
                .output()?;
            if !ancestor.status.success() {
                problems.push(format!("merge: {} isn't merged into {} yet", st.branch, st.base));
            }
        }
        other => bail!("task {} is at an unknown stage '{other}'", st.id),
    }
    Ok(problems)
}

/// Points the task's CONTEXT.md table at the current stage.
pub fn set_current_stage(paths: &Paths, st: &State) -> Result<()> {
    let ctx = paths.task_dir(&st.id)?.join("CONTEXT.md");
    let s = read(&ctx)?;
    let stage = &st.stage;
    std::fs::write(
        &ctx,
        STAGE_ROW_RE
            .replace_all(&s, |c: &regex::Captures| format!("{} {stage} |", &c[1]))
            .as_ref(),
    )?;
    Ok(())
}

pub struct NewTask<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub request: &'a str,
    pub repo: &'a Path,
    pub base: &'a str,
    pub test: &'a str,
    pub model: &'a str,
}

/// Makes the task folder from the ICM template and the worktree on a new branch.
pub fn create(paths: &Paths, t: &NewTask) -> Result<State> {
    let tdir = paths.task_dir(t.id)?;
    if tdir.exists() {
        bail!("exists: {}", tdir.display());
    }
    let repo = std::fs::canonicalize(t.repo).with_context(|| format!("no repo at {}", t.repo.display()))?;
    git(&repo, &["rev-parse", "--git-dir"])?;
    let branch = format!("kyber/task-{}", t.id);
    let wt = paths.worktrees.join(format!("task-{}", t.id));
    std::fs::create_dir_all(&paths.tasks)?;
    std::fs::create_dir_all(&paths.worktrees)?;
    copy_tree(&paths.pi_dir.join("icm/template"), &tdir)?;
    let wt_s = wt.to_string_lossy().into_owned();
    git(&repo, &["worktree", "add", "-b", &branch, &wt_s, t.base])?;
    git(&wt, &["config", "extensions.worktreeConfig", "true"])?;
    let hooks = std::fs::canonicalize(paths.pi_dir.join("hooks"))?;
    git(
        &wt,
        &["config", "--worktree", "core.hooksPath", &hooks.to_string_lossy()],
    )?;
    let repo_s = repo.to_string_lossy().into_owned();
    fill(
        &tdir,
        &[
            ("TASK_ID", t.id),
            ("TITLE", t.title),
            ("REQUEST", t.request),
            ("REPO", &wt_s), // where the code is edited, never the repo it came from
            ("BRANCH", &branch),
            ("MODEL", t.model),
        ],
    )?;
    let st = State {
        id: t.id.into(),
        title: t.title.into(),
        repo: repo_s,
        base: t.base.into(),
        branch,
        worktree: wt_s,
        stage: STAGES[0].into(),
        triage: String::new(),
        zone: String::new(),
        spec: String::new(),
        spec_approved: false,
        test_cmd: t.test.into(),
        model: t.model.into(),
        created: now(),
        history: vec![HistoryEntry {
            stage: STAGES[0].into(),
            at: now(),
        }],
    };
    paths.save(&st)?;
    Ok(st)
}

/// Passes the gate: copies outputs forward and moves to the next stage. Call only once `checks` is empty.
pub fn advance(paths: &Paths, mut st: State) -> Result<State> {
    let tdir = paths.task_dir(&st.id)?;
    let cur = st.stage.clone();
    // Record in the task folder which boxes the runner ticked.
    let triage = delegate_triage(paths, &st)?;
    let ctx = tdir.join(&cur).join("CONTEXT.md");
    let mut text = read(&ctx)?;
    for gate in unticked(&text) {
        if runner_verifies(&st, &cur, &triage, &gate) {
            text = text.replace(&format!("- [ ] {gate}"), &format!("- [x] {gate} (kyber-task)"));
        }
    }
    std::fs::write(&ctx, text)?;
    if cur == STAGES[0] {
        let f = brief_facts(paths, &st)?;
        st.triage = f.triage;
        st.zone = if f.paths.iter().any(|(_, z)| *z == Zone::Own) {
            "own"
        } else {
            "delegate"
        }
        .into();
        st.spec = f.spec;
        st.spec_approved = st.zone == "own"; // you ticked the spec box to pass this gate
        fill(&tdir.join("CONTEXT.md"), &[("TRIAGE", &st.triage), ("ZONE", &st.zone)])?;
    }
    let i = STAGES
        .iter()
        .position(|s| *s == cur)
        .ok_or_else(|| anyhow!("task {} is at stage '{cur}'", st.id))?;
    let next = STAGES.get(i + 1).copied().unwrap_or("done");
    for (src, name) in copy_in(next) {
        std::fs::copy(tdir.join(src).join("out.md"), tdir.join(next).join(name))?;
    }
    if next == "04_quiz" {
        let diff = git(Path::new(&st.worktree), &["diff", &format!("{}...HEAD", st.base)])?;
        std::fs::write(tdir.join(next).join("diff.patch"), diff)?;
    }
    st.stage = next.into();
    st.history.push(HistoryEntry {
        stage: next.into(),
        at: now(),
    });
    paths.save(&st)?;
    if next != "done" {
        set_current_stage(paths, &st)?;
    } else {
        let _ = git(Path::new(&st.repo), &["worktree", "remove", &st.worktree]);
    }
    Ok(st)
}

/// How to start Pi on a task's current stage.
pub struct PiLaunch {
    pub cmd: Vec<String>,
    /// Extra environment for Pi and the pre-commit hook.
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
}

pub fn pi_command(paths: &Paths, st: &State, runner: &Path) -> Result<PiLaunch> {
    let tdir = paths.task_dir(&st.id)?;
    let stage = st.stage.as_str();
    let mut files = vec![tdir.join("CONTEXT.md"), tdir.join(stage).join("CONTEXT.md")];
    files.extend(copy_in(stage).iter().map(|(_, n)| tdir.join(stage).join(n)));
    // The stage's own out.md too: it holds the template the gate reads.
    files.push(tdir.join(stage).join("out.md"));
    if stage == "04_quiz" {
        files.push(tdir.join(stage).join("diff.patch"));
    }
    let msg = format!(
        "Do stage {stage} of task {} only, following its CONTEXT.md. Write your result to {}, keeping the headings, tables and **Field:** lines it already has. Don't open other stage folders.",
        st.id,
        tdir.join(stage).join("out.md").display()
    );
    let mut cmd = vec![
        paths.pi_bin.clone(),
        "-e".into(),
        paths.pi_dir.join("extensions/zone-gate.ts").display().to_string(),
    ];
    cmd.extend(files.iter().filter(|f| f.exists()).map(|f| format!("@{}", f.display())));
    cmd.push(msg);
    let env = vec![
        ("KYBER_TASK_DIR".into(), tdir.display().to_string()),
        ("KYBER_STAGE".into(), stage.into()),
        ("KYBER_AGENT".into(), "1".into()),
        ("KYBER_REPO".into(), st.repo.clone()),
        (
            "KYBER_SPEC_APPROVED".into(),
            if st.spec_approved { "1" } else { "0" }.into(),
        ),
        ("KYBER_TASK_BIN".into(), runner.display().to_string()),
    ];
    Ok(PiLaunch {
        cmd,
        env,
        cwd: PathBuf::from(&st.worktree),
    })
}

/// Shell-style display of a command: arguments with spaces are JSON-quoted.
pub fn show_cmd(cmd: &[String]) -> String {
    cmd.iter()
        .map(|c| {
            if c.contains(' ') {
                serde_json::Value::from(c.as_str()).to_string()
            } else {
                c.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
