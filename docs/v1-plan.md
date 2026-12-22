# v1 build plan

[← roadmap](roadmap.md)

**Built (by 2026-12-20). Kept as history; for how hive works now see [hived](components/hived.md) and [architecture](architecture.md).**

How v1 ([hived](components/hived.md) + the read-only [dashboard](components/dashboard.md)) is built, on top of the [hived contract](hived-contract.md). `hived/Cargo.toml` and `hived/Cargo.lock` are serial files, so new crates come in H0 alone.

| Id | Task | files | depends |
|---|---|---|---|
| H0 | Add `rmcp`, `globset` and tokio features (`sync`, `io-std`, `time`); declare empty `pub mod store;` and `pub mod mcp;`. Follow-up: `tokio-stream` (`time`, `sync`) for H3's live stream, approved by the user | `hived/Cargo.toml`, `hived/Cargo.lock`, `hived/src/lib.rs`, `hived/src/store/mod.rs`, `hived/src/mcp/mod.rs` | contract |
| H1 | Storage: `SqliteStore` implementing `HiveTools` and `Store`; atomic claim (`BEGIN IMMEDIATE` + the unique index); globset overlap; board import/export to `.hive/board.md`; `events.jsonl` import | `hived/src/store/**`, `hived/tests/store_*.rs` | H0 |
| H2 | MCP server: `hived --mcp` over stdio with rmcp, wrapping any `HiveTools`; find the project from `hive.toml` in the working directory; plugin `.mcp.json` | `hived/src/mcp/**`, `hived/src/main.rs`, `.mcp.json` | H0 |
| H3 | HTTP + dashboard: real SSE stream polling `events_after`, `spawn_blocking`, dashboard HTML/JS (no build step) | `hived/src/http.rs`, `hived/assets/**`, `hived/tests/http_*.rs` | H0 |
| H4 | Hooks post events to hived (`POST /events`), falling back to `.hive/events.jsonl` | `scripts/**`, `hooks/**` | contract |
| H5 | Integration: wire `SqliteStore` into main and MCP; the first `--mcp` starts the web server; end-to-end test with parallel claimers (no double claims). From H4: hived listens on `HIVE_PORT` too (default 7473), and records a project's folder from MCP startup, since events carry only the project name. From H2: declare the MCP server in `plugin.json` instead of the root `.mcp.json`, which also loads as a project server in hive's own sessions, giving two `hive` servers (H5 owns `.mcp.json` and `.claude-plugin/plugin.json` for this) | `hived/src/main.rs`, `hived/src/mcp/**`, `hived/tests/e2e_*.rs` | H1, H2, H3 |
| H6 | Skills use the MCP tools: `/hive:build` with no id, `/hive:ask` → `ask` | `skills/**`, `agents/**` | H2 |

H0–H4 are merged (73 tests). H5 and H6 can run in parallel, since their files don't overlap. Earlier, H1–H3 ran in parallel: their files don't overlap. H2 and H3 test against fakes of `HiveTools` / `Store`, so they don't wait for H1.

## Status
H0–H6 are merged on `main` (75 tests). The end-to-end test races 8 `hived --mcp` processes for 6 tasks with no double claims, and the dashboard was watched updating live. **Not yet seen with real Claude Code sessions doing real work**, which is the roadmap's "done when".

## v1.1 follow-ups
Found while building H1–H6. Each changes the contract, so they go together.

| Id | Problem | Fix |
|---|---|---|
| F1 | Claims record no session id, so `session.end` never ends the claim's agent; the dashboard keeps showing it active | Pass the Claude Code session id to `hived --mcp` (check `CLAUDE_CODE_SESSION_ID` matches the hooks' `session_id` in a real session) |
| F2 | No tool adds a task, and a re-plan isn't picked up. Seen in kiln: the organiser wrote T14 straight into the database by hand: the board is imported only once, and hived never writes `board.md` back, so the file falls behind | Import a changed board by merging tasks (never undoing claims); write `board.md` back after each change |
| F3 | No tool ticks a done-when item (manual or not), so confirmed checks stay undone in hived. Seen in kiln: T2's measured item was ticked in `board.md` only | Add `tick(id, item)` |
| F4 | `ask` takes no `about` or `context`, though questions store both | Add both as optional inputs |
| F5 | Two sessions starting together on an empty database can both import the board, undoing a claim in between | Do "import only if empty" in one transaction |
| F6 | Only `/hive:build` moves stages; the gate doesn't, and `/hive:review` doesn't move tasks to `needs-you` or back to `building` | Gate moves `building` → `verifying` → result; review moves on findings |
