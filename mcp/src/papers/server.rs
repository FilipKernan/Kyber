//! The papers MCP server.
//!
//! Read tools: search_papers, get_paper, recent_papers, get_citations.
//! Write tools: add_paper, tag_paper, add_citations (internal to the paper store, never outbound).
//! Runs behind the MCP gateway; bots never reach it directly.

use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Citation, CitationIn, Paper, PaperRef, PaperStore, citation_view};

const INSTRUCTIONS: &str = "Kyber's paper store. Search before adding; add_paper never overwrites. \
Record what a paper cites with add_citations (or cites on add_paper); get_citations shows a paper's \
references and the stored papers that cite it. Return references, not summaries written in place of reading.";

fn clamp(limit: Option<u32>) -> usize {
    limit.unwrap_or(10).clamp(1, 50) as usize
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Words to look for in titles, tags, abstracts and authors.
    pub query: String,
    /// At most this many results (1 to 50, default 10).
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetArgs {
    pub paper_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RecentArgs {
    /// At most this many results (1 to 50, default 10).
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddArgs {
    pub title: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub authors: Vec<String>,
    pub year: Option<i32>,
    #[serde(default, rename = "abstract")]
    pub abstract_text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Which bot or person filed it.
    #[serde(default)]
    pub added_by: String,
    /// Papers this one cites, from its reference list.
    #[serde(default)]
    pub cites: Vec<CitationIn>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CiteArgs {
    /// The citing paper (must be in the store).
    pub paper_id: String,
    /// Papers it cites. Repeats are merged, so adding the same list twice is safe.
    pub cites: Vec<CitationIn>,
}

/// One reference, and whether the cited paper is in the store (then get_paper works on its id).
#[derive(Debug, Serialize, JsonSchema)]
pub struct CitedPaper {
    #[serde(flatten)]
    pub citation: Citation,
    pub in_store: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Citations {
    pub paper: PaperRef,
    /// What this paper cites.
    pub cites: Vec<CitedPaper>,
    /// Stored papers that cite this one, newest first.
    pub cited_by: Vec<PaperRef>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TagArgs {
    pub paper_id: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct PaperList {
    pub papers: Vec<PaperRef>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Added {
    pub created: bool,
    pub paper: PaperRef,
}

#[derive(Clone)]
pub struct PapersServer {
    store: Arc<dyn PaperStore>,
    pub tool_router: ToolRouter<Self>,
}

/// A failed call comes back as a tool error (`isError: true`) with the reason as text,
/// so the model sees it and can try again, rather than as a protocol error.
type Answer<T> = Result<Json<T>, String>;

impl PapersServer {
    pub fn new(store: Arc<dyn PaperStore>) -> PapersServer {
        PapersServer {
            store,
            tool_router: Self::tool_router(),
        }
    }

    async fn citations(&self, id: String) -> Answer<Citations> {
        let missing = not_found(&id);
        let view = self
            .with_store(move |s| Ok(citation_view(s.all()?, &id)))
            .await?
            .ok_or(missing)?;
        Ok(Json(Citations {
            paper: view.paper.short(),
            cites: view
                .cites
                .into_iter()
                .map(|(citation, in_store)| CitedPaper { citation, in_store })
                .collect(),
            cited_by: view.cited_by.iter().map(Paper::short).collect(),
        }))
    }

    /// Run a store call off the async runtime (the SurfSense store blocks on HTTP).
    async fn with_store<T, F>(&self, f: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce(&dyn PaperStore) -> anyhow::Result<T> + Send + 'static,
    {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || f(store.as_ref()))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("{e:#}"))
    }
}

fn not_found(id: &str) -> String {
    format!("no paper {id}")
}

fn resolve(cites: &[CitationIn]) -> Result<Vec<Citation>, String> {
    cites
        .iter()
        .map(|c| c.resolve().map_err(|e| format!("{e:#}")))
        .collect()
}

#[tool_router]
impl PapersServer {
    #[tool(description = "Search stored papers by words in title, tags, abstract and authors.")]
    async fn search_papers(&self, Parameters(a): Parameters<SearchArgs>) -> Answer<PaperList> {
        let limit = clamp(a.limit);
        let found = self.with_store(move |s| s.search(&a.query, limit)).await?;
        Ok(Json(PaperList {
            papers: found.iter().map(Paper::short).collect(),
        }))
    }

    #[tool(description = "Get one stored paper by id, with abstract and authors.")]
    async fn get_paper(&self, Parameters(a): Parameters<GetArgs>) -> Answer<Paper> {
        let id = a.paper_id.clone();
        match self.with_store(move |s| s.get(&a.paper_id)).await? {
            Some(p) => Ok(Json(p)),
            None => Err(not_found(&id)),
        }
    }

    #[tool(description = "List the most recently added papers.")]
    async fn recent_papers(&self, Parameters(a): Parameters<RecentArgs>) -> Answer<PaperList> {
        let limit = clamp(a.limit);
        let found = self.with_store(move |s| s.recent(limit)).await?;
        Ok(Json(PaperList {
            papers: found.iter().map(Paper::short).collect(),
        }))
    }

    #[tool(description = "Add a paper. An existing paper with the same id keeps its details; \
only new references in `cites` are added to it.")]
    async fn add_paper(&self, Parameters(a): Parameters<AddArgs>) -> Answer<Added> {
        let cites = resolve(&a.cites)?;
        let paper = Paper {
            cites,
            url: a.url,
            authors: a.authors,
            year: a.year,
            abstract_text: a.abstract_text,
            tags: a.tags,
            added_by: a.added_by,
            ..Paper::new(&a.title)
        };
        let (paper, created) = self
            .with_store(move |s| {
                let cites = paper.cites.clone();
                let (stored, created) = s.add(paper)?;
                if !created && !cites.is_empty() {
                    s.add_citations(&stored.id, &cites)?;
                }
                Ok((stored, created))
            })
            .await?;
        Ok(Json(Added {
            created,
            paper: paper.short(),
        }))
    }

    #[tool(description = "Record papers that a stored paper cites (its reference list). \
Cited papers need not be in the store.")]
    async fn add_citations(&self, Parameters(a): Parameters<CiteArgs>) -> Answer<Citations> {
        let cites = resolve(&a.cites)?;
        let id = a.paper_id.clone();
        if self
            .with_store(move |s| s.add_citations(&a.paper_id, &cites))
            .await?
            .is_none()
        {
            return Err(not_found(&id));
        }
        self.citations(id).await
    }

    #[tool(description = "What a stored paper cites, and which stored papers cite it.")]
    async fn get_citations(&self, Parameters(a): Parameters<GetArgs>) -> Answer<Citations> {
        self.citations(a.paper_id).await
    }

    #[tool(description = "Add tags to a stored paper.")]
    async fn tag_paper(&self, Parameters(a): Parameters<TagArgs>) -> Answer<PaperRef> {
        let id = a.paper_id.clone();
        match self.with_store(move |s| s.tag(&a.paper_id, &a.tags)).await? {
            Some(p) => Ok(Json(p.short())),
            None => Err(not_found(&id)),
        }
    }
}

#[tool_handler]
impl ServerHandler for PapersServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("kyber-papers", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}
