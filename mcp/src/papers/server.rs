//! The papers MCP server.
//!
//! Read tools: search_papers, get_paper, recent_papers.
//! Write tools: add_paper, tag_paper (internal to the paper store, never outbound).
//! Runs behind the MCP gateway; bots never reach it directly.

use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Paper, PaperRef, PaperStore};

const INSTRUCTIONS: &str = "Kyber's paper store. Search before adding; add_paper never overwrites. \
Return references, not summaries written in place of reading.";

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

    #[tool(description = "Add a paper. Leaves an existing paper with the same id unchanged.")]
    async fn add_paper(&self, Parameters(a): Parameters<AddArgs>) -> Answer<Added> {
        let paper = Paper {
            url: a.url,
            authors: a.authors,
            year: a.year,
            abstract_text: a.abstract_text,
            tags: a.tags,
            added_by: a.added_by,
            ..Paper::new(&a.title)
        };
        let (paper, created) = self.with_store(move |s| s.add(paper)).await?;
        Ok(Json(Added {
            created,
            paper: paper.short(),
        }))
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
