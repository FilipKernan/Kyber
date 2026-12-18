//! Read-only MCP server over the markdown task queue, for Dispatcher and the morning cron.
//!
//! Tools: list_tasks, show_task. No tool creates, advances or changes a task: those stay with
//! you and `kyber-task`, so a bot can report the queue but never move a gate.

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::task::{HistoryEntry, Paths, check_id, checks, waits_on};

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListArgs {
    /// Include finished tasks too.
    #[serde(default)]
    pub include_done: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShowArgs {
    pub task_id: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TaskLine {
    pub id: String,
    pub title: String,
    pub stage: String,
    pub triage: Option<String>,
    pub waits_on: String,
    /// When the task reached its current stage.
    pub since: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TaskList {
    pub tasks: Vec<TaskLine>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Step {
    pub stage: String,
    pub at: String,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct TaskReport {
    pub id: String,
    pub title: String,
    pub stage: String,
    pub triage: String,
    pub zone: String,
    pub branch: String,
    pub history: Vec<Step>,
    pub gate_open: bool,
    pub gate_problems: Vec<String>,
}

#[derive(Clone)]
pub struct TasksServer {
    paths: Paths,
    pub tool_router: ToolRouter<Self>,
}

impl TasksServer {
    pub fn new(paths: Paths) -> TasksServer {
        TasksServer {
            paths,
            tool_router: Self::tool_router(),
        }
    }
}

fn step(h: &HistoryEntry) -> Step {
    Step {
        stage: h.stage.clone(),
        at: h.at.clone(),
    }
}

pub fn list_tasks(paths: &Paths, include_done: bool) -> anyhow::Result<TaskList> {
    let tasks = paths
        .all()?
        .into_iter()
        .filter(|st| include_done || st.stage != "done")
        .map(|st| TaskLine {
            waits_on: waits_on(&st.stage).into(),
            since: st.history.last().map(|h| h.at.clone()).unwrap_or_default(),
            triage: Some(st.triage.clone()).filter(|t| !t.is_empty()),
            id: st.id,
            title: st.title,
            stage: st.stage,
        })
        .collect();
    Ok(TaskList { tasks })
}

pub fn show_task(paths: &Paths, task_id: &str) -> Result<TaskReport, String> {
    check_id(task_id).map_err(|e| e.to_string())?;
    let st = paths.load(task_id).map_err(|_| format!("no task {task_id}"))?;
    // a half-filled out.md shouldn't break the report
    let problems = checks(paths, &st).unwrap_or_else(|e| vec![format!("couldn't run gate checks: {e:#}")]);
    Ok(TaskReport {
        gate_open: problems.is_empty(),
        gate_problems: problems,
        history: st.history.iter().map(step).collect(),
        id: st.id,
        title: st.title,
        stage: st.stage,
        triage: st.triage,
        zone: st.zone,
        branch: st.branch,
    })
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tool_router]
impl TasksServer {
    #[tool(description = "List Pi code tasks in the queue: stage, triage and what each waits on.")]
    async fn list_tasks(&self, Parameters(a): Parameters<ListArgs>) -> Result<Json<TaskList>, String> {
        let paths = self.paths.clone();
        blocking(move || list_tasks(&paths, a.include_done).map_err(|e| format!("{e:#}")))
            .await
            .map(Json)
    }

    #[tool(description = "One task's state and what still keeps its current gate shut.")]
    async fn show_task(&self, Parameters(a): Parameters<ShowArgs>) -> Result<Json<TaskReport>, String> {
        let paths = self.paths.clone();
        blocking(move || show_task(&paths, &a.task_id)).await.map(Json)
    }
}

#[tool_handler]
impl ServerHandler for TasksServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("kyber-tasks", env!("CARGO_PKG_VERSION")))
            .with_instructions("Kyber's Pi task queue, read-only. Report it; only Filip moves a gate.")
    }
}
