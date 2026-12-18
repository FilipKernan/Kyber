//! Kyber's paper store and its MCP server.
//!
//! The server talks to a store through the small [`PaperStore`] trait, so the
//! backing system can change without touching bots or the gateway:
//!
//! - [`local::LocalStore`]: one JSON file per paper in a folder.
//! - [`surfsense::SurfSenseStore`]: notes in a SurfSense workspace, through the
//!   API of SurfSense's Docker image.

pub mod local;
pub mod server;
pub mod surfsense;

use std::sync::{Arc, LazyLock};

use anyhow::{Result, bail};
use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Paper {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default, rename = "abstract")]
    pub abstract_text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub added_by: String,
    #[serde(default)]
    pub added_at: String,
}

/// What lists return: enough to pick a paper, without the abstract.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PaperRef {
    pub id: String,
    pub title: String,
    pub year: Option<i32>,
    pub url: String,
    pub tags: Vec<String>,
}

impl Paper {
    pub fn new(title: &str) -> Paper {
        Paper {
            id: String::new(),
            title: title.to_string(),
            url: String::new(),
            authors: vec![],
            year: None,
            abstract_text: String::new(),
            tags: vec![],
            added_by: String::new(),
            added_at: String::new(),
        }
    }

    pub fn short(&self) -> PaperRef {
        PaperRef {
            id: self.id.clone(),
            title: self.title.clone(),
            year: self.year,
            url: self.url.clone(),
            tags: self.tags.clone(),
        }
    }
}

pub trait PaperStore: Send + Sync {
    fn search(&self, query: &str, limit: usize) -> Result<Vec<Paper>>;
    fn get(&self, id: &str) -> Result<Option<Paper>>;
    fn recent(&self, limit: usize) -> Result<Vec<Paper>>;
    /// Returns (paper, created). An existing id is left as it is (no overwrite).
    fn add(&self, paper: Paper) -> Result<(Paper, bool)>;
    fn tag(&self, id: &str, tags: &[String]) -> Result<Option<Paper>>;
}

static ARXIV: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"arxiv\.org/(?:abs|pdf)/([0-9]{4}\.[0-9]{4,5})").unwrap());
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9]+").unwrap());
static SAFE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]+$").unwrap());

/// Stable id: the arXiv id when the URL has one, else a hash of the URL or title.
pub fn paper_id_for(title: &str, url: &str) -> String {
    if let Some(c) = ARXIV.captures(url) {
        return format!("arxiv-{}", &c[1]);
    }
    let key = if url.is_empty() { title } else { url }.trim().to_lowercase();
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("p-{}", &hex[..12])
}

/// Ids double as file names in the local store, so only a safe set of characters.
pub fn check_id(id: &str) -> Result<()> {
    if !SAFE_ID.is_match(id) || id == "." || id == ".." {
        bail!("bad paper id: {id:?}");
    }
    Ok(())
}

fn words(text: &str) -> Vec<String> {
    WORD.find_iter(&text.to_lowercase())
        .map(|m| m.as_str().to_string())
        .collect()
}

pub fn normalize_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .map(|t| t.trim().to_lowercase())
        .filter(|t| !t.is_empty())
        .collect()
}

/// Word-count ranking shared by the stores: a hit in the title or tags counts 3,
/// in the abstract or authors 1. Ties go to the newest paper.
pub fn rank(papers: Vec<Paper>, query: &str, limit: usize) -> Vec<Paper> {
    let terms = words(query);
    if terms.is_empty() {
        return vec![];
    }
    let mut scored: Vec<(usize, Paper)> = papers
        .into_iter()
        .filter_map(|p| {
            let head = words(&format!("{} {}", p.title, p.tags.join(" ")));
            let body = words(&format!("{} {}", p.abstract_text, p.authors.join(" ")));
            let count = |ws: &[String], t: &String| ws.iter().filter(|w| *w == t).count();
            let score: usize = terms.iter().map(|t| 3 * count(&head, t) + count(&body, t)).sum();
            (score > 0).then_some((score, p))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.added_at.cmp(&a.1.added_at)));
    scored.into_iter().take(limit).map(|(_, p)| p).collect()
}

pub fn newest(mut papers: Vec<Paper>, limit: usize) -> Vec<Paper> {
    papers.sort_by(|a, b| b.added_at.cmp(&a.added_at));
    papers.truncate(limit);
    papers
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// The store named by `KYBER_PAPERS_STORE` (`local`, the default, or `surfsense`).
pub fn open_store_from_env() -> Result<Arc<dyn PaperStore>> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    match env("KYBER_PAPERS_STORE").as_deref().unwrap_or("local") {
        "local" => {
            let dir = env("KYBER_PAPERS_DIR").unwrap_or_else(|| {
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
                format!("{home}/.local/share/kyber/papers")
            });
            Ok(Arc::new(local::LocalStore::open(dir)?))
        }
        "surfsense" => {
            let url = env("KYBER_SURFSENSE_URL").unwrap_or_else(|| "http://surfsense/api".into());
            let workspace = env("KYBER_SURFSENSE_WORKSPACE").unwrap_or_else(|| "My Workspace".into());
            Ok(Arc::new(surfsense::SurfSenseStore::new(&url, &workspace)))
        }
        other => bail!("unknown KYBER_PAPERS_STORE: {other}"),
    }
}
