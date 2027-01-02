//! End to end: a task through all five stages in a throwaway git repo, plus the pre-commit hook.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use kyber_task::server::{TasksServer, list_tasks, show_task};
use kyber_task::task::Paths;
use serde_json::Value;

const ZONES: &str = "default: delegate\nzones:\n  own:\n    - \"src/planning/**\"\n  delegate:\n    - \"tools/**\"\n";
const BIN: &str = env!("CARGO_BIN_EXE_kyber-task");

struct Fx {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

impl Fx {
    fn new() -> Fx {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let repo = root.join("repo");
        std::fs::create_dir_all(repo.join("tools")).unwrap();
        let fx = Fx { _tmp: tmp, root, repo };
        fx.git(&fx.repo, &["init", "-q", "-b", "main"], &[]);
        std::fs::write(fx.repo.join("zones.yaml"), ZONES).unwrap();
        std::fs::write(
            fx.repo.join("tools/x.py"),
            "# HUMAN-OWNED: keep\nA = 1\n# END HUMAN-OWNED\n",
        )
        .unwrap();
        fx.git(&fx.repo, &["add", "-A"], &[]);
        fx.git(&fx.repo, &["commit", "-qm", "init"], &[]);
        fx
    }

    fn cmd(&self, prog: &str) -> Command {
        let mut c = Command::new(prog);
        for k in ["KYBER_AGENT", "KYBER_STAGE", "KYBER_SPEC_APPROVED"] {
            c.env_remove(k);
        }
        c.env("KYBER_TASKS_DIR", self.root.join("tasks"))
            .env("KYBER_WORKTREES_DIR", self.root.join("wt"))
            .env("KYBER_PI_BIN", "pi")
            .env("KYBER_TASK_BIN", BIN)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        c
    }

    fn git_out(&self, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
        self.cmd("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn git(&self, dir: &Path, args: &[&str], env: &[(&str, &str)]) {
        let o = self.git_out(dir, args, env);
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    fn task(&self, args: &[&str]) -> (bool, String) {
        let o = self.cmd(BIN).args(args).output().unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
        )
    }

    fn ok(&self, args: &[&str]) -> String {
        let (ok, out) = self.task(args);
        assert!(ok, "{args:?}: {out}");
        out
    }

    fn fail(&self, args: &[&str]) -> String {
        let (ok, out) = self.task(args);
        assert!(!ok, "{args:?} should fail: {out}");
        out
    }

    fn tdir(&self, p: &str) -> PathBuf {
        self.root.join("tasks/task-1").join(p)
    }

    fn edit(&self, p: &Path, f: impl FnOnce(String) -> String) {
        std::fs::write(p, f(std::fs::read_to_string(p).unwrap())).unwrap();
    }

    fn tick(&self, stage: &str) {
        self.edit(&self.tdir(&format!("{stage}/CONTEXT.md")), |s| {
            s.replace("- [ ]", "- [x]")
        });
    }

    fn state(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.tdir("state.json")).unwrap()).unwrap()
    }

    fn paths(&self) -> Paths {
        Paths {
            pi_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join(".."),
            tasks: self.root.join("tasks"),
            worktrees: self.root.join("wt"),
            pi_bin: "pi".into(),
        }
    }
}

fn agent(stage: &str, spec: bool) -> [(&'static str, &'static str); 3] {
    let stage: &'static str = Box::leak(stage.to_owned().into_boxed_str());
    [
        ("KYBER_AGENT", "1"),
        ("KYBER_STAGE", stage),
        ("KYBER_SPEC_APPROVED", if spec { "1" } else { "0" }),
    ]
}

#[test]
fn full_flow() {
    let fx = Fx::new();
    let repo = fx.repo.to_string_lossy().into_owned();
    fx.ok(&[
        "new",
        "1",
        "Tune planner",
        "Make the planner cost tunable",
        "--repo",
        &repo,
        "--test",
        "test -f tools/x.py",
    ]);
    let wt = fx.root.join("wt/task-1");
    assert!(wt.join("zones.yaml").exists());
    assert!(
        std::fs::read_to_string(fx.tdir("01_brief/CONTEXT.md"))
            .unwrap()
            .contains("Make the planner cost tunable")
    );

    // 01 -> 02: zone gate
    let out = fx.fail(&["check", "1"]);
    assert!(out.contains("tick:") && out.contains("Triage"), "{out}");
    let brief = fx.tdir("01_brief/out.md");
    fx.edit(&brief, |b| {
        b.replace("| | |", "| src/planning/cost.cpp | own |\n| tools/x.py | delegate |")
            .replace("**Triage:** trivial / standard / deep", "**Triage:** standard")
    });
    fx.tick("01_brief");
    assert!(fx.fail(&["check", "1"]).contains("need an approved spec"));
    fx.edit(&brief, |b| {
        b.lines()
            .map(|l| {
                if l.starts_with("**Spec:**") {
                    "**Spec:** docs/design/cost.md"
                } else {
                    l
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    });
    fx.ok(&["advance", "1"]);
    let st = fx.state();
    assert_eq!(
        (st["stage"].as_str(), st["zone"].as_str(), st["triage"].as_str()),
        (Some("02_scaffold"), Some("own"), Some("standard"))
    );
    assert_eq!(st["spec_approved"], Value::Bool(true));
    assert!(fx.tdir("02_scaffold/brief.md").exists());
    assert!(
        std::fs::read_to_string(fx.tdir("CONTEXT.md"))
            .unwrap()
            .contains("| Current stage | 02_scaffold |")
    );

    // 02: scaffold, committed as the agent; FB comments hold the gate
    std::fs::create_dir_all(wt.join("src/planning")).unwrap();
    let cost = wt.join("src/planning/cost.cpp");
    std::fs::write(
        &cost,
        "double cost() {\n  // HUMAN-OWNED: cost terms\n  // END HUMAN-OWNED\n}\n// FB: weights?\n",
    )
    .unwrap();
    fx.git(&wt, &["add", "-A"], &[]);
    fx.git(&wt, &["commit", "-qm", "scaffold"], &agent("02_scaffold", true));
    fx.tick("02_scaffold");
    assert!(
        fx.fail(&["check", "1"])
            .contains("unresolved FB at src/planning/cost.cpp:5")
    );
    fx.edit(&cost, |s| s.replace("// FB: weights?\n", ""));
    fx.git(&wt, &["commit", "-qam", "answer FB"], &agent("02_scaffold", true));
    fx.ok(&["advance", "1"]);

    // 03: the hook stops agent commits to Own-zone files and to regions
    assert!(
        fx.fail(&["check", "1"])
            .contains("HUMAN-OWNED region 'cost terms' in src/planning/cost.cpp is still empty")
    );
    fx.edit(&cost, |s| s.replace("  // END", "  return 1.0;\n  // END"));
    fx.git(&wt, &["add", "-A"], &[]);
    let r = fx.git_out(&wt, &["commit", "-qm", "agent fills core"], &agent("03_impl", true));
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("Own-zone"));
    fx.git(&wt, &["reset", "-q"], &[]);
    let x = wt.join("tools/x.py");
    fx.edit(&x, |s| s.replace("A = 1", "A = 2"));
    fx.git(&wt, &["add", "tools/x.py"], &[]);
    let r = fx.git_out(&wt, &["commit", "-qm", "agent edits region"], &agent("03_impl", true));
    assert!(String::from_utf8_lossy(&r.stderr).contains("HUMAN-OWNED region(s) changed"));
    fx.git(&wt, &["checkout", "-q", "HEAD", "--", "tools/x.py"], &[]);
    std::fs::write(wt.join("tools/y.py"), "B = 1\n").unwrap();
    fx.git(&wt, &["add", "tools/y.py"], &[]);
    fx.git(&wt, &["commit", "-qm", "agent delegate code"], &agent("03_impl", true));
    fx.git(&wt, &["add", "-A"], &[]);
    fx.git(&wt, &["commit", "-qm", "my core"], &[]); // your own commit: no KYBER_AGENT

    fx.tick("03_impl");
    let impl_md = fx.tdir("03_impl/out.md");
    fx.edit(&impl_md, |s| s.replace("| | | | |", "| | | cost drops 10% | |"));
    assert!(fx.fail(&["check", "1"]).contains("no prediction"));
    fx.edit(&impl_md, |s| {
        s.replace("| | | cost drops 10% | |", "| drops | 0.6 | cost drops 10% | yes |")
    });
    fx.ok(&["advance", "1"]);
    assert!(
        std::fs::read_to_string(fx.tdir("04_quiz/diff.patch"))
            .unwrap()
            .contains("cost terms")
    );

    // the MCP view of the same queue
    let paths = fx.paths();
    let list = list_tasks(&paths, false).unwrap();
    assert_eq!(list.tasks.len(), 1);
    assert_eq!(list.tasks[0].stage, "04_quiz");
    assert_eq!(list.tasks[0].waits_on, "your teach-back");
    let report = show_task(&paths, "1").unwrap();
    assert!(!report.gate_open && report.gate_problems.iter().any(|p| p.contains("0 of 1")));
    assert_eq!(show_task(&paths, "nope").unwrap_err(), "no task nope");
    assert!(show_task(&paths, "../x").is_err());

    // 04: standard triage needs one OK answer and a teach-back
    assert!(fx.fail(&["check", "1"]).contains("0 of 1"));
    let quiz = fx.tdir("04_quiz/out.md");
    fx.edit(&quiz, |s| {
        s.replace("**In my words:**", "**In my words:** cost is a weighted sum")
            .replace("| | | |", "| why 1.0? | placeholder weight | OK |")
    });
    fx.tick("04_quiz");
    fx.ok(&["advance", "1"]);

    // 05: done only once the branch is in main
    fx.edit(&fx.tdir("05_merge/out.md"), |s| {
        s.replace("**Merged:** (commit)", "**Merged:** abc123")
    });
    assert!(fx.fail(&["check", "1"]).contains("isn't merged"));
    fx.git(&fx.repo, &["merge", "-q", "--ff-only", "kyber/task-1"], &[]);
    fx.ok(&["advance", "1"]);
    assert_eq!(fx.state()["stage"], "done");
    assert!(!wt.exists());
    assert!(fx.ok(&["list"]).contains("done"));
    assert!(list_tasks(&paths, false).unwrap().tasks.is_empty());
    assert_eq!(list_tasks(&paths, true).unwrap().tasks.len(), 1);
}

#[test]
fn pi_command() {
    let fx = Fx::new();
    fx.ok(&["new", "1", "T", "R", "--repo", &fx.repo.to_string_lossy()]);
    let out = fx.ok(&["pi", "1", "--dry-run"]);
    assert!(out.contains("zone-gate.ts"), "{out}");
    assert!(out.contains("KYBER_STAGE=01_brief"));
    assert!(out.contains("KYBER_TASK_BIN="));
    assert!(out.contains(&format!("@{}", fx.tdir("01_brief/CONTEXT.md").display())));
    // the model sees the template it has to fill in
    assert!(
        out.contains(&format!("@{}", fx.tdir("01_brief/out.md").display())),
        "{out}"
    );
    assert!(!out.contains("02_scaffold"));
    assert!(
        fx.fail(&["new", "../x", "T", "R", "--repo", &fx.repo.to_string_lossy()])
            .contains("task id")
    );
}

#[test]
fn mcp_tools() {
    let fx = Fx::new();
    let server = TasksServer::new(fx.paths());
    let mut names: Vec<String> = server
        .tool_router
        .list_all()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    names.sort();
    assert_eq!(names, ["list_tasks", "show_task"]);
}

#[test]
fn a_new_task_asks_for_the_daily_model_name() {
    let fx = Fx::new();
    fx.ok(&["new", "1", "T", "R", "--repo", &fx.repo.to_string_lossy()]);
    let shown = std::fs::read_dir(fx.root.join("tasks"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let context = std::fs::read_to_string(shown.path().join("CONTEXT.md")).unwrap();
    assert!(context.contains("| Model | kyber-daily "), "{context}");
}

#[test]
fn delegate_task_needs_no_hand_ticks() {
    let fx = Fx::new();
    let repo = fx.repo.to_string_lossy().into_owned();
    fx.ok(&["new", "1", "T", "R", "--repo", &repo, "--test", "test -f tools/x.py"]);
    let brief = |triage: &str| {
        fx.edit(&fx.tdir("01_brief/out.md"), |b| {
            b.replace("| | |", "| tools/x.py | delegate |").replace(
                "**Triage:** trivial / standard / deep",
                &format!("**Triage:** {triage}"),
            )
        })
    };
    brief("trivial");
    std::fs::write(fx.root.join("wt/task-1/tools/y.py"), "B = 1\n").unwrap(); // the task's work
    for stage in ["01_brief", "02_scaffold", "03_impl"] {
        fx.ok(&["advance", "1"]);
        let ctx = std::fs::read_to_string(fx.tdir(&format!("{stage}/CONTEXT.md"))).unwrap();
        assert!(!ctx.contains("- [ ]") && ctx.contains("(kyber-task)"), "{stage}: {ctx}");
    }
    // the quiz still needs its own evidence
    assert!(fx.fail(&["check", "1"]).contains("SKIP: trivial"));
}

#[test]
fn reviews_and_quiz_stay_yours_above_trivial() {
    let fx = Fx::new();
    let repo = fx.repo.to_string_lossy().into_owned();
    fx.ok(&["new", "1", "T", "R", "--repo", &repo]);
    fx.edit(&fx.tdir("01_brief/out.md"), |b| {
        b.replace("| | |", "| tools/x.py | delegate |")
            .replace("**Triage:** trivial / standard / deep", "**Triage:** standard")
    });
    fx.ok(&["advance", "1"]);
    let out = fx.fail(&["check", "1"]);
    assert!(out.contains("tick: Reviewed in Zed") && !out.contains("FB:"), "{out}");
    fx.tick("02_scaffold");
    fx.ok(&["advance", "1"]);
    // no --test command, so nobody but you has checked the tests
    let out = fx.fail(&["check", "1"]);
    assert!(
        out.contains("tick: Tests pass") && !out.contains("tick: Every experiment"),
        "{out}"
    );
}

// ------------------------------------------------------------------ `auto`: worker, checker, PR

/// A stand-in for Pi. As the worker it writes each stage's out.md (leaving Triage blank, as the
/// local model did) and the code at 03. As the checker (last argument starts with REVIEW) it
/// prints `$VERDICT`.
const FAKE_PI: &str = r#"#!/bin/sh
for last; do :; done
case "$last" in REVIEW*) echo "looked at it"; echo "VERDICT: ${VERDICT:-PASS}"; exit 0 ;; esac
out="$KYBER_TASK_DIR/$KYBER_STAGE/out.md"
case "$KYBER_STAGE" in
  01_brief) printf '# Brief\n\n**Problem:** add y\n\n| Path | Zone |\n|---|---|\n| %s | %s |\n\n**Spec:** n/a\n' "${TOUCH:-tools/y.py}" "${ZONE:-delegate}" >"$out" ;;
  02_scaffold) echo "scaffold: tools/y.py" >"$out" ;;
  03_impl) [ -n "$NO_CODE" ] || echo 'B = 1' >tools/y.py; echo "implemented y" >"$out" ;;
esac
"#;

/// Records its arguments and prints a PR link.
const FAKE_GH: &str = r#"#!/bin/sh
printf '%s\n' "$@" >"$GH_LOG"
echo https://example.invalid/pr/1
"#;

impl Fx {
    fn auto(&self, env: &[(&str, &str)]) -> (bool, String) {
        use std::os::unix::fs::PermissionsExt;
        let bin = self.root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (name, body) in [("pi", FAKE_PI), ("gh", FAKE_GH)] {
            let p = bin.join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let o = self
            .cmd(BIN)
            .args(["auto", "1"])
            .env("KYBER_PI_BIN", bin.join("pi"))
            .env("PATH", path)
            .env("GH_LOG", self.root.join("gh.log"))
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        (o.status.success(), text)
    }

    fn new_task(&self) {
        let repo = self.repo.to_string_lossy().into_owned();
        self.ok(&[
            "new",
            "1",
            "Add y",
            "R",
            "--repo",
            &repo,
            "--test",
            "test -f tools/y.py",
        ]);
    }

    fn with_origin(&self) -> PathBuf {
        let origin = self.root.join("origin.git");
        let o = origin.to_string_lossy().into_owned();
        self.git(&self.root, &["init", "-q", "--bare", &o], &[]);
        self.git(&self.repo, &["remote", "add", "origin", &o], &[]);
        origin
    }
}

#[test]
fn auto_takes_a_delegate_task_to_a_pull_request() {
    let fx = Fx::new();
    let origin = fx.with_origin();
    fx.new_task();
    let (ok, out) = fx.auto(&[]);
    assert!(ok, "{out}");
    assert!(out.contains("https://example.invalid/pr/1"), "{out}");
    assert_eq!(fx.state()["stage"], "04_quiz");
    assert_eq!(fx.state()["triage"], "trivial"); // the worker left it out; one delegate file
    fx.git(&origin, &["cat-file", "-e", "kyber/task-1:tools/y.py"], &[]);
    let body = std::fs::read_to_string(fx.tdir("pr.md")).unwrap();
    for want in [
        "**Triage:** trivial",
        "scaffold: tools/y.py",
        "implemented y",
        "VERDICT: PASS",
    ] {
        assert!(body.contains(want), "{want} missing from {body}");
    }
    let gh = std::fs::read_to_string(fx.root.join("gh.log")).unwrap();
    assert!(gh.contains("--body-file") && gh.contains("kyber/task-1"), "{gh}");
}

#[test]
fn auto_without_a_remote_leaves_the_description_in_the_task_folder() {
    let fx = Fx::new();
    fx.new_task();
    let (ok, out) = fx.auto(&[]);
    assert!(ok && out.contains("pr.md"), "{out}");
    assert!(!fx.root.join("gh.log").exists());
}

#[test]
fn auto_stops_when_the_checker_says_no() {
    let fx = Fx::new();
    fx.with_origin();
    fx.new_task();
    let (ok, out) = fx.auto(&[("VERDICT", "FAIL the brief is empty")]);
    assert!(!ok && out.contains("the brief is empty"), "{out}");
    assert_eq!(fx.state()["stage"], "01_brief");
    assert!(!fx.root.join("gh.log").exists());
}

#[test]
fn auto_leaves_own_zone_work_to_you() {
    let fx = Fx::new();
    fx.new_task();
    let (ok, out) = fx.auto(&[("TOUCH", "src/planning/cost.cpp"), ("ZONE", "own")]);
    assert!(!ok && out.contains("Own"), "{out}");
    assert_eq!(fx.state()["stage"], "01_brief");
}

/// A model that writes its report but no code, as one did on `htpc`. The tests already pass.
#[test]
fn auto_never_passes_an_implementation_that_changed_nothing() {
    let fx = Fx::new();
    fx.with_origin();
    let repo = fx.repo.to_string_lossy().into_owned();
    fx.ok(&["new", "1", "Add y", "R", "--repo", &repo, "--test", "true"]);
    let (ok, out) = fx.auto(&[("NO_CODE", "1")]);
    assert!(!ok && out.contains("no code changed"), "{out}");
    assert!(!out.contains("stage 03_impl: passed"), "{out}");
    assert_eq!(fx.state()["stage"], "03_impl");
}

/// Work that landed in the repo itself instead of the task's worktree is named.
#[test]
fn an_empty_worktree_names_changes_left_in_the_repo() {
    let fx = Fx::new();
    fx.with_origin();
    let repo = fx.repo.to_string_lossy().into_owned();
    fx.ok(&["new", "1", "Add y", "R", "--repo", &repo, "--test", "true"]);
    std::fs::write(fx.repo.join("tools/stray.py"), "B = 1\n").unwrap();
    let (ok, out) = fx.auto(&[("NO_CODE", "1")]);
    assert!(!ok && out.contains("tools/stray.py"), "{out}");
}

/// The model writes wherever the task's CONTEXT.md says the code is. On `htpc` that was the main
/// repo, so Pi's work landed there and the worktree stayed empty.
#[test]
fn a_task_points_the_model_at_its_worktree_not_the_repo() {
    let fx = Fx::new();
    fx.new_task();
    let ctx = std::fs::read_to_string(fx.tdir("CONTEXT.md")).unwrap();
    let repo = std::fs::canonicalize(&fx.repo).unwrap();
    assert!(ctx.contains(&fx.root.join("wt/task-1").display().to_string()), "{ctx}");
    assert!(!ctx.contains(&repo.display().to_string()), "{ctx}");
    // and the zone gate is told which folder to keep shell commands out of
    let out = fx.ok(&["pi", "1", "--dry-run"]);
    assert!(out.contains(&format!("KYBER_REPO={}", repo.display())), "{out}");
}
