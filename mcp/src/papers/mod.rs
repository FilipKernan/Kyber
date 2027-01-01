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

use std::collections::HashMap;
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
    /// What this paper cites (its reference list), as far as a bot has recorded it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cites: Vec<Citation>,
}

/// One entry in a paper's reference list. The cited paper doesn't have to be in
/// the store: `id` is the id it has or would get there, so the link resolves as
/// soon as someone files it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Citation {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub year: Option<i32>,
}

/// A reference as a bot gives it.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct CitationIn {
    /// The cited paper's id in the store, if you know it. Otherwise it's worked out from the URL or title.
    #[serde(default)]
    pub paper_id: Option<String>,
    pub title: String,
    /// arXiv or DOI link where there is one; it makes the id match the stored paper.
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub year: Option<i32>,
}

impl CitationIn {
    pub fn resolve(&self) -> Result<Citation> {
        let id = match self.paper_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => {
                check_id(id)?;
                id.to_string()
            }
            None => {
                if self.title.trim().is_empty() && self.url.trim().is_empty() {
                    bail!("a citation needs a title, a url or a paper_id");
                }
                paper_id_for(&self.title, self.url.trim())
            }
        };
        Ok(Citation {
            id,
            title: self.title.trim().to_string(),
            url: self.url.trim().to_string(),
            year: self.year,
        })
    }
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
            cites: vec![],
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
    /// Add to a paper's reference list (no duplicates). None if the paper isn't stored.
    fn add_citations(&self, id: &str, cites: &[Citation]) -> Result<Option<Paper>>;
    /// Every stored paper.
    fn all(&self) -> Result<Vec<Paper>>;
    /// Stored papers whose reference list includes `id`, newest first.
    fn cited_by(&self, id: &str) -> Result<Vec<Paper>> {
        Ok(citing(self.all()?, id))
    }
}

static ARXIV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:arxiv\.org/(?:abs|pdf|html)/|10\.48550/arxiv\.)([0-9]{4}\.[0-9]{4,5})").unwrap()
});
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

/// A title reduced to its words, so case and punctuation don't matter.
fn title_key(title: &str) -> String {
    words(title).join(" ")
}

/// A year apart is the same paper (preprint, then publication); a missing year says nothing.
fn years_agree(a: Option<i32>, b: Option<i32>) -> bool {
    a.zip(b).is_none_or(|(a, b)| a.abs_diff(b) <= 1)
}

/// Whether two ids can't be the same paper: two different arXiv ids never are.
fn distinct_arxiv(a: &str, b: &str) -> bool {
    a != b && a.starts_with("arxiv-") && b.starts_with("arxiv-")
}

/// `existing` plus the new references, in order, once each and never the paper itself.
/// A repeat with more detail (a URL or year the first one lacked) fills those in. The same
/// title with a URL on only one side counts as a repeat, and the URL's id wins.
pub fn merge_citations(own_id: &str, existing: &[Citation], new: &[Citation]) -> Vec<Citation> {
    let mut out: Vec<Citation> = Vec::with_capacity(existing.len() + new.len());
    for c in existing.iter().chain(new) {
        if c.id == own_id {
            continue;
        }
        let key = title_key(&c.title);
        let same = out.iter().position(|o| o.id == c.id).or_else(|| {
            out.iter().position(|o| {
                !key.is_empty()
                    && title_key(&o.title) == key
                    && (o.url.is_empty() || c.url.is_empty())
                    && years_agree(o.year, c.year)
                    && !distinct_arxiv(&o.id, &c.id)
            })
        });
        match same {
            Some(i) => {
                let o = &mut out[i];
                if o.url.is_empty() {
                    // An id made from the title alone gives way to the one made from the URL.
                    if !c.url.is_empty() && o.id == paper_id_for(&o.title, "") {
                        o.id = c.id.clone();
                    }
                    o.url = c.url.clone();
                }
                if o.year.is_none() {
                    o.year = c.year;
                }
                if o.title.is_empty() {
                    o.title = c.title.clone();
                }
            }
            None => out.push(c.clone()),
        }
    }
    out
}

/// Finds the stored paper a reference points to: by id, else by title, since printed
/// reference lists often have no link.
struct Index<'a> {
    ids: HashMap<&'a str, &'a Paper>,
    titles: HashMap<String, Vec<&'a Paper>>,
}

impl<'a> Index<'a> {
    fn new(papers: &'a [Paper]) -> Index<'a> {
        let mut titles: HashMap<String, Vec<&Paper>> = HashMap::new();
        for p in papers {
            titles.entry(title_key(&p.title)).or_default().push(p);
        }
        titles.remove("");
        Index {
            ids: papers.iter().map(|p| (p.id.as_str(), p)).collect(),
            titles,
        }
    }

    fn find(&self, c: &Citation) -> Option<&'a Paper> {
        self.ids.get(c.id.as_str()).copied().or_else(|| {
            self.titles
                .get(&title_key(&c.title))?
                .iter()
                .copied()
                .find(|p| years_agree(p.year, c.year) && !distinct_arxiv(&p.id, &c.id))
        })
    }
}

pub fn citing(papers: Vec<Paper>, id: &str) -> Vec<Paper> {
    let index = Index::new(&papers);
    let found = papers
        .iter()
        .filter(|p| p.id != id && p.cites.iter().any(|c| index.find(c).is_some_and(|t| t.id == id)))
        .cloned()
        .collect();
    newest(found, usize::MAX)
}

/// One paper's place in the citation graph.
pub struct CitationView {
    pub paper: Paper,
    /// Each reference, and whether it is stored (its `id` is then the stored paper's).
    pub cites: Vec<(Citation, bool)>,
    pub cited_by: Vec<Paper>,
}

/// Worked out from one read of the whole store, however long the reference list is.
pub fn citation_view(papers: Vec<Paper>, id: &str) -> Option<CitationView> {
    let index = Index::new(&papers);
    let paper = index.ids.get(id).map(|p| (*p).clone())?;
    let cites = paper
        .cites
        .iter()
        .filter_map(|c| match index.find(c) {
            Some(target) if target.id == paper.id => None,
            Some(target) => Some((
                Citation {
                    id: target.id.clone(),
                    ..c.clone()
                },
                true,
            )),
            None => Some((c.clone(), false)),
        })
        .collect();
    let cited_by = citing(papers, id);
    Some(CitationView { paper, cites, cited_by })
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
