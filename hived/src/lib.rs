//! hived: hive's per-machine server. Shared task board and event log in SQLite,
//! MCP tools for agents, HTTP for hooks and the live dashboard.
//! Contract: docs/components/hived.md and docs/hived-contract.md.

pub mod board;
pub mod db;
pub mod event;
pub mod gate_queue;
pub mod http;
pub mod http_records;
pub mod mcp;
pub mod model;
pub mod pause;
pub mod redact;
pub mod settings;
pub mod store;
pub mod tools;
pub mod upgrade;
