//! `hived`: serves the HTTP API and dashboard on 127.0.0.1:7473.
//! `hived --mcp`: serves MCP over stdio for one session, bound to the project whose `hive.toml`
//! is in the working directory or a parent. Storage is wired in by task H5; until then every
//! tool answers a `storage` error (or `NoProject` outside a hive project).

use anyhow::{Result, bail};
use hived::{db, http, mcp};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => serve().await,
        Some("--mcp") => serve_mcp().await,
        Some(other) => bail!("unknown argument `{other}`. Usage: hived [--mcp]"),
    }
}

async fn serve() -> Result<()> {
    let path = db::default_path()?;
    db::open(&path)?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, http::PORT));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("hived: {} on http://{addr}", path.display());
    axum::serve(listener, http::router(Arc::new(http::EmptyStore))).await?;
    Ok(())
}

/// stdout carries MCP, so everything for people goes to stderr.
async fn serve_mcp() -> Result<()> {
    let cwd = std::env::current_dir()?;
    match mcp::project::find(&cwd) {
        Ok(project) => {
            eprintln!(
                "hived --mcp: project `{}` at {}",
                project.name,
                project.root.display()
            );
            mcp::serve_stdio(mcp::Unavailable::storage_not_wired()).await
        }
        Err(e) => {
            eprintln!("hived --mcp: {e}; every tool will say so");
            mcp::serve_stdio(mcp::Unavailable::no_project()).await
        }
    }
}
