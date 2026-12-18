//! Kyber papers MCP server.
//!
//!   kyber-papers                                   stdio
//!   kyber-papers --http --host 0.0.0.0 --port 8940 streamable HTTP at /mcp
//!
//! Store: KYBER_PAPERS_STORE=local (KYBER_PAPERS_DIR) or surfsense
//! (KYBER_SURFSENSE_URL, KYBER_SURFSENSE_WORKSPACE).

use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use rmcp::ServiceExt;
use rmcp::transport::stdio;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use kyber_mcp::papers::open_store_from_env;
use kyber_mcp::papers::server::PapersServer;

#[derive(Parser)]
#[command(version, about = "Kyber papers MCP server")]
struct Args {
    /// Serve streamable HTTP instead of stdio.
    #[arg(long)]
    http: bool,
    #[arg(long, env = "KYBER_PAPERS_HOST", default_value = "127.0.0.1")]
    host: String,
    #[arg(long, env = "KYBER_PAPERS_PORT", default_value_t = 8940)]
    port: u16,
    /// Host names the HTTP server answers to (DNS-rebinding guard), comma-separated.
    #[arg(
        long,
        env = "KYBER_PAPERS_ALLOWED_HOSTS",
        default_value = "papers,localhost,127.0.0.1",
        value_delimiter = ','
    )]
    allowed_hosts: Vec<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let store = open_store_from_env()?;
    if !args.http {
        PapersServer::new(store).serve(stdio()).await?.waiting().await?;
        return Ok(());
    }
    let hosts: Vec<String> = args
        .allowed_hosts
        .iter()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .collect();
    let service = StreamableHttpService::new(
        move || Ok(PapersServer::new(Arc::clone(&store))),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default().with_allowed_hosts(hosts),
    );
    let app = axum::Router::new().route_service("/mcp", service);
    let listener = tokio::net::TcpListener::bind((args.host.as_str(), args.port)).await?;
    eprintln!("kyber-papers on http://{}/mcp", listener.local_addr()?);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
