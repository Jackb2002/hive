//! `hived`: serves the HTTP API and dashboard on 127.0.0.1:7473.
//! `hived --mcp`: serves MCP over stdio for one session (not wired yet).

use anyhow::{Result, bail};
use hived::{db, http};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => serve().await,
        Some("--mcp") => bail!("hived --mcp: the MCP server is not built yet"),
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
