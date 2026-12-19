//! Papers as notes in a SurfSense workspace.
//!
//! Talks to the API that SurfSense's Docker image serves under `/api`
//! (`ghcr.io/modsetter/surfsense`, routes read from `surfsense_local/backend`
//! on 2026-12-18). Sign-in is off for that container (`SURFSENSE_AUTH=none`),
//! and only this server shares its Docker network, so no password is involved.
//!
//! Each paper is one note. The note reads well in SurfSense (title, authors,
//! link, tags, abstract) and ends with a fenced `kyber-paper` JSON block, which
//! is what this store reads back. SurfSense lets a note's content change but not
//! its metadata, so the block, not the metadata, is the record.
//!
//! SurfSense's API is not one of its frozen contracts, so pin the image version
//! in `mcp/compose.yaml` and re-run the tests here after an update.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::json;
use ureq::Agent;

use super::{Citation, Paper, PaperStore, citing, merge_citations, newest, normalize_tags, now, paper_id_for, rank};

const FENCE: &str = "```kyber-paper\n";
const PAGE: usize = 200;

#[derive(Deserialize)]
struct Workspace {
    id: i64,
    name: String,
}

#[derive(Deserialize)]
struct DocRow {
    id: i64,
    title: String,
}

#[derive(Deserialize)]
struct DocDetail {
    id: i64,
    title: String,
    content: Option<String>,
}

struct Entry {
    title: String,
    /// `None` for a note that isn't a paper (no `kyber-paper` block).
    paper: Option<Paper>,
}

#[derive(Default)]
struct Cache {
    workspace: Option<i64>,
    notes: HashMap<i64, Entry>,
}

pub struct SurfSenseStore {
    base: String,
    workspace_name: String,
    agent: Agent,
    cache: Mutex<Cache>,
}

/// The note body for a paper: readable text, then the record SurfSense keeps for us.
pub fn note_content(p: &Paper) -> String {
    let mut out = format!("# {}\n\n", p.title);
    let byline: Vec<String> = [p.authors.join(", "), p.year.map(|y| y.to_string()).unwrap_or_default()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    if !byline.is_empty() {
        out += &format!("{}\n\n", byline.join(", "));
    }
    if !p.url.is_empty() {
        out += &format!("{}\n\n", p.url);
    }
    if !p.tags.is_empty() {
        out += &format!("Tags: {}\n\n", p.tags.join(", "));
    }
    if !p.abstract_text.is_empty() {
        out += &format!("{}\n\n", p.abstract_text);
    }
    if !p.cites.is_empty() {
        out += &format!("## Cites ({})\n\n", p.cites.len());
        for c in &p.cites {
            let year = c.year.map(|y| format!(" ({y})")).unwrap_or_default();
            let url = if c.url.is_empty() {
                String::new()
            } else {
                format!(" {}", c.url)
            };
            out += &format!("- {}{year}{url}\n", c.title);
        }
        out += "\n";
    }
    let record = serde_json::to_string_pretty(p).expect("a paper always serializes");
    out += &format!(
        "<!-- Kept by Kyber's papers server; edit the text above, not this block. -->\n{FENCE}{record}\n```\n"
    );
    out
}

/// The paper recorded in a note, if it has a `kyber-paper` block.
pub fn parse_note(content: &str) -> Option<Paper> {
    let start = content.rfind(FENCE)? + FENCE.len();
    let end = start + content[start..].find("\n```")?;
    serde_json::from_str(&content[start..end]).ok()
}

impl SurfSenseStore {
    pub fn new(base_url: &str, workspace: &str) -> SurfSenseStore {
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        SurfSenseStore {
            base: base_url.trim_end_matches('/').to_string(),
            workspace_name: workspace.to_string(),
            agent,
            cache: Mutex::new(Cache::default()),
        }
    }

    fn read<T: serde::de::DeserializeOwned>(&self, what: &str, resp: ureq::http::Response<ureq::Body>) -> Result<T> {
        let status = resp.status();
        let mut body = resp.into_body();
        if !status.is_success() {
            let text = body.read_to_string().unwrap_or_default();
            bail!(
                "SurfSense {what}: HTTP {status}: {}",
                text.chars().take(300).collect::<String>()
            );
        }
        body.read_json()
            .with_context(|| format!("SurfSense {what}: unexpected answer"))
    }

    fn workspace(&self, cache: &mut Cache) -> Result<i64> {
        if let Some(id) = cache.workspace {
            return Ok(id);
        }
        let resp = self.agent.get(format!("{}/workspaces", self.base)).call()?;
        let list: Vec<Workspace> = self.read("list workspaces", resp)?;
        let ws = list
            .iter()
            .find(|w| w.name == self.workspace_name)
            .ok_or_else(|| anyhow!("SurfSense has no workspace named {:?}", self.workspace_name))?;
        cache.workspace = Some(ws.id);
        Ok(ws.id)
    }

    fn docs_url(&self, ws: i64) -> String {
        format!("{}/workspaces/{ws}/documents", self.base)
    }

    /// Bring the cache in line with the workspace's notes: drop deleted ones, read
    /// new or renamed ones.
    fn refresh(&self, cache: &mut Cache) -> Result<i64> {
        let ws = self.workspace(cache)?;
        let mut rows: Vec<DocRow> = Vec::new();
        loop {
            let resp = self
                .agent
                .get(self.docs_url(ws))
                .query("document_type", "NOTE")
                .query("limit", PAGE.to_string())
                .query("offset", rows.len().to_string())
                .call()?;
            let page: Vec<DocRow> = self.read("list notes", resp)?;
            let done = page.len() < PAGE;
            rows.extend(page);
            if done {
                break;
            }
        }
        let live: HashMap<i64, String> = rows.into_iter().map(|r| (r.id, r.title)).collect();
        cache.notes.retain(|id, _| live.contains_key(id));
        for (id, title) in &live {
            if cache.notes.get(id).is_some_and(|e| &e.title == title) {
                continue;
            }
            let resp = self.agent.get(format!("{}/{id}", self.docs_url(ws))).call()?;
            let doc: DocDetail = self.read("read note", resp)?;
            let paper = doc.content.as_deref().and_then(parse_note);
            cache.notes.insert(
                doc.id,
                Entry {
                    title: doc.title,
                    paper,
                },
            );
        }
        Ok(ws)
    }

    fn papers(cache: &Cache) -> Vec<Paper> {
        let mut ids: Vec<&i64> = cache.notes.keys().collect();
        ids.sort();
        ids.into_iter().filter_map(|id| cache.notes[id].paper.clone()).collect()
    }

    fn find(cache: &Cache, paper_id: &str) -> Option<(i64, Paper)> {
        cache
            .notes
            .iter()
            .filter_map(|(doc, e)| e.paper.as_ref().map(|p| (*doc, p)))
            .find(|(_, p)| p.id == paper_id)
            .map(|(doc, p)| (doc, p.clone()))
    }

    /// Replace a paper's note text with its current record.
    fn rewrite(&self, cache: &mut Cache, ws: i64, doc: i64, paper: &Paper) -> Result<()> {
        let resp = self
            .agent
            .patch(format!("{}/{doc}", self.docs_url(ws)))
            .send_json(json!({"content": note_content(paper)}))?;
        let row: DocRow = self.read("edit note", resp)?;
        cache.notes.insert(
            doc,
            Entry {
                title: row.title,
                paper: Some(paper.clone()),
            },
        );
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl PaperStore for SurfSenseStore {
    fn search(&self, query: &str, limit: usize) -> Result<Vec<Paper>> {
        let mut cache = self.lock();
        self.refresh(&mut cache)?;
        Ok(rank(Self::papers(&cache), query, limit))
    }

    fn get(&self, id: &str) -> Result<Option<Paper>> {
        let mut cache = self.lock();
        self.refresh(&mut cache)?;
        Ok(Self::find(&cache, id).map(|(_, p)| p))
    }

    fn recent(&self, limit: usize) -> Result<Vec<Paper>> {
        let mut cache = self.lock();
        self.refresh(&mut cache)?;
        Ok(newest(Self::papers(&cache), limit))
    }

    fn add(&self, mut paper: Paper) -> Result<(Paper, bool)> {
        let mut cache = self.lock();
        let ws = self.refresh(&mut cache)?;
        if paper.id.is_empty() {
            paper.id = paper_id_for(&paper.title, &paper.url);
        }
        if let Some((_, existing)) = Self::find(&cache, &paper.id) {
            return Ok((existing, false));
        }
        if paper.added_at.is_empty() {
            paper.added_at = now();
        }
        paper.tags = normalize_tags(&paper.tags);
        paper.cites = merge_citations(&paper.id, &[], &paper.cites);
        let title: String = paper.title.trim().chars().take(500).collect();
        let body = json!({
            "title": if title.is_empty() { paper.id.clone() } else { title },
            "content": note_content(&paper),
            "document_metadata": {"kyber_paper_id": paper.id},
        });
        let resp = self.agent.post(self.docs_url(ws)).send_json(&body)?;
        let doc: DocDetail = self.read("write note", resp)?;
        cache.notes.insert(
            doc.id,
            Entry {
                title: doc.title,
                paper: Some(paper.clone()),
            },
        );
        Ok((paper, true))
    }

    fn tag(&self, id: &str, tags: &[String]) -> Result<Option<Paper>> {
        let mut cache = self.lock();
        let ws = self.refresh(&mut cache)?;
        let Some((doc, mut paper)) = Self::find(&cache, id) else {
            return Ok(None);
        };
        let mut all = paper.tags.clone();
        all.extend(normalize_tags(tags));
        all.sort();
        all.dedup();
        paper.tags = all;
        self.rewrite(&mut cache, ws, doc, &paper)?;
        Ok(Some(paper))
    }

    fn add_citations(&self, id: &str, cites: &[Citation]) -> Result<Option<Paper>> {
        let mut cache = self.lock();
        let ws = self.refresh(&mut cache)?;
        let Some((doc, mut paper)) = Self::find(&cache, id) else {
            return Ok(None);
        };
        paper.cites = merge_citations(&paper.id, &paper.cites, cites);
        self.rewrite(&mut cache, ws, doc, &paper)?;
        Ok(Some(paper))
    }

    fn cited_by(&self, id: &str) -> Result<Vec<Paper>> {
        let mut cache = self.lock();
        self.refresh(&mut cache)?;
        Ok(citing(Self::papers(&cache), id))
    }
}
