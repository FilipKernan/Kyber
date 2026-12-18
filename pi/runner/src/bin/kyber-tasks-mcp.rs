//! Read-only MCP server over Kyber's task queue (list_tasks, show_task).
//!
//!   kyber-tasks-mcp                 stdio (Hermes or Pi spawns it)
//!   kyber-tasks-mcp --http 8941     streamable HTTP on 127.0.0.1:8941/mcp
//!
//! Reads KYBER_TASKS_DIR like the runner.

use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use rmcp::ServiceExt;
use rmcp::transport::stdio;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use kyber_task::server::TasksServer;
use kyber_task::task::Paths;

#[derive(Parser)]
#[command(version, about = "Read-only MCP server over Kyber's task queue")]
struct Args {
    /// Serve streamable HTTP on 127.0.0.1:PORT/mcp instead of stdio.
    #[arg(long, value_name = "PORT")]
    http: Option<u16>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let paths = Paths::from_env();
    let Some(port) = args.http else {
        TasksServer::new(paths).serve(stdio()).await?.waiting().await?;
        return Ok(());
    };
    let service = StreamableHttpService::new(
        move || Ok(TasksServer::new(paths.clone())),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default(),
    );
    let app = axum::Router::new().route_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    eprintln!("kyber-tasks-mcp on http://{}/mcp", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
