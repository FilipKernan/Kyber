//! `zones.yaml` and HUMAN-OWNED regions, shared by the task runner and the pre-commit hook.
//!
//! Same rules as `pi/extensions/zone-core.ts` (both are tested against `pi/tests/cases.json`):
//! - zones.yaml: `default:` plus `zones: { own: [...], delegate: [...] }`; the first matching
//!   pattern wins in file order; `**` crosses folders, `*` and `?` don't.
//! - A region starts on a line containing `HUMAN-OWNED` and ends on the next line containing
//!   `END HUMAN-OWNED`. Agents may add regions, never change or remove one.

use std::path::Path;

use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Own,
    Delegate,
}

impl Zone {
    pub fn parse(s: &str) -> Option<Zone> {
        match s {
            "own" => Some(Zone::Own),
            "delegate" => Some(Zone::Delegate),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Zone::Own => "own",
            Zone::Delegate => "delegate",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Zones {
    pub default: Zone,
    pub rules: Vec<(Zone, String)>,
    pub solution_options: String,
}

impl Default for Zones {
    fn default() -> Self {
        Zones {
            default: Zone::Delegate,
            rules: vec![],
            solution_options: "off".into(),
        }
    }
}

fn unquote(s: &str) -> &str {
    s.trim_matches(|c| c == '\'' || c == '"')
}

/// Parses the small zones.yaml schema without a YAML library.
pub fn parse_zones(text: &str) -> Zones {
    let mut out = Zones::default();
    let mut section: Option<Zone> = None;
    for raw in text.lines() {
        if raw.trim_start().starts_with('#') {
            continue;
        }
        let line = raw.split(" #").next().unwrap_or("").trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let s = line.trim();
        if indent == 0 {
            let (key, val) = s.split_once(':').unwrap_or((s, ""));
            let val = unquote(val.trim());
            section = None;
            if key == "default" {
                if let Some(z) = Zone::parse(val) {
                    out.default = z;
                }
            } else if key == "solution_options" {
                out.solution_options = val.to_owned();
            }
        } else if let Some(z) = s.strip_suffix(':').and_then(Zone::parse) {
            section = Some(z);
        } else if let (Some(item), Some(z)) = (s.strip_prefix("- "), section) {
            out.rules.push((z, unquote(item.trim()).to_owned()));
        }
    }
    out
}

pub fn glob_to_regex(pattern: &str) -> Regex {
    let mut rx = String::from("^");
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("**/") {
            rx.push_str("(?:.*/)?");
            rest = r;
            continue;
        }
        if let Some(r) = rest.strip_prefix("**") {
            rx.push_str(".*");
            rest = r;
            continue;
        }
        match c {
            '*' => rx.push_str("[^/]*"),
            '?' => rx.push_str("[^/]"),
            other => rx.push_str(&regex::escape(&other.to_string())),
        }
        rest = &rest[c.len_utf8()..];
    }
    rx.push('$');
    Regex::new(&rx).expect("an escaped glob is a valid regex")
}

pub fn zone_of(zones: &Zones, rel_path: &str) -> Zone {
    let mut p = rel_path.replace('\\', "/");
    while let Some(r) = p.strip_prefix("./") {
        p = r.to_owned();
    }
    for (zone, pat) in &zones.rules {
        if glob_to_regex(pat).is_match(&p) || pat.strip_suffix("/**").is_some_and(|dir| p == dir) {
            return *zone;
        }
    }
    zones.default
}

/// The worktree's zones.yaml, or everything Delegate when it has none.
pub fn load_zones(repo: &Path) -> Zones {
    std::fs::read_to_string(repo.join("zones.yaml"))
        .map(|t| parse_zones(&t))
        .unwrap_or_default()
}

/// Region label and full region text (markers included), in file order. Unclosed regions run to the end.
pub fn regions(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut found: Vec<(String, String)> = vec![];
    let mut i = 0;
    while i < lines.len() {
        if lines[i].contains("HUMAN-OWNED") && !lines[i].contains("END HUMAN-OWNED") {
            let after = lines[i].split_once("HUMAN-OWNED").map(|(_, a)| a).unwrap_or("");
            let label = after.trim_matches(|c| " :-*/#\r\n".contains(c));
            let label = if label.is_empty() { "unlabeled" } else { label };
            let mut j = i + 1;
            while j < lines.len() && !lines[j].contains("END HUMAN-OWNED") {
                j += 1;
            }
            // repeated labels count up, so moving code around keeps keys stable
            let mut key = label.to_owned();
            let mut n = 1;
            while found.iter().any(|(k, _)| *k == key) {
                n += 1;
                key = format!("{label}#{n}");
            }
            found.push((key, lines[i..(j + 1).min(lines.len())].concat()));
            i = j + 1;
        } else {
            i += 1;
        }
    }
    found
}

/// Labels of regions in `before` that are missing or changed in `after`.
pub fn regions_broken(before: &str, after: &str) -> Vec<String> {
    let a = regions(after);
    regions(before)
        .into_iter()
        .filter(|(k, v)| !a.iter().any(|(ak, av)| ak == k && av == v))
        .map(|(k, _)| k)
        .collect()
}
