# Contract: hived

[← hived](components/hived.md)

The interfaces of [hived](components/hived.md) that v1's build tasks code against. The code in `hived/` is the source of truth; this page says where to look and what each part promises. **Changing any of it is a breaking change** ([rules](rules.md)).

## Code layout
| File | Holds |
|---|---|
| `hived/migrations/0001_init.sql` | The SQLite schema; later migrations: `0002` `task.tick`, `0003` `merge.approved` and `settings.changed`, `0004` `tasks.role` |
| `hived/src/db.rs` | Opening `~/.hive/hive.db` (or `$HIVE_DB`), WAL, running migrations |
| `hived/src/model.rs` | `Stage`, `Level`, `Task`, `CheckItem`, `Question`; the stage-move table |
| `hived/src/event.rs` | `Event`, `EventKind`, typed `data` per kind, `Event::validate` |
| `hived/src/board.rs` | `.hive/board.md` parser and writer |
| `hived/src/tools.rs` | `HiveTools`: the MCP tools' inputs, outputs and errors |
| `hived/src/http.rs` | Routes, JSON shapes, and the `Store` trait the routes read through |
| `hived/src/main.rs` | `hived` (web server only) and `hived --mcp` (MCP over stdio, plus the web server if the port is free) |

## Crates
`tokio`, `axum`, `rusqlite` (with `bundled`), `serde`, `serde_json`, `anyhow`, `thiserror`. `rmcp` joins with the MCP task, `globset` with the overlap check.

**`rusqlite`, not `sqlx`:** one small local file, a handful of queries, and the claim must be one short write transaction; plain synchronous calls do that simply. `sqlx`'s compile-time query checks need a database at build time, and its async pool adds nothing for SQLite, which serializes writers anyway. `bundled` compiles SQLite in, so there's no system library to install. HTTP handlers should call the store through `spawn_blocking` once it is real.

## Storage
One file, `~/.hive/hive.db`, shared by every `hived` process on the machine: WAL mode, 5 s busy timeout, foreign keys on. `PRAGMA user_version` counts the migrations applied. Timestamps are UTC ISO 8601 text; list columns are JSON text.

| Table | Key | Notes |
|---|---|---|
| `projects` | `name` (`project.name` in `hive.toml`) | `root` is the main checkout, `config` the `hive.toml` text |
| `tasks` | `(project, id)` | `stage` checked against the [stages](stages.md); `depends`, `files`, `done_when` as JSON; `blocked_from` + `blocked_reason` while blocked; `stage_since` |
| `agents` | `id` | One row per running agent instance: role, level, model, session, `stopped_at` |
| `assignments` | `id` | task ↔ agent ↔ session ↔ branch/worktree. **A unique index allows one open assignment (no `ended_at`) per task: that is the atomic claim.** `end_reason`: released, done, abandoned |
| `events` | `id` (autoincrement) | Append-only, `kind` checked against [events](events.md). `id` is the stream cursor. No foreign keys, so hooks can send before a project is registered |
| `questions` | `(project, id)` | `Q1`…; `about` project/hive; `status` open/answered |

Tests in `db.rs` insert every `Stage`, `EventKind` and `Level` to keep the SQL and the enums in step.

## Stage moves
`move_task` allows only these (`Stage::can_move_to`). Any stage but `done` may go to `blocked`; leaving `blocked` returns to the stage it was blocked from.

| From | To |
|---|---|
| `backlog` | `spec` |
| `spec` | `planned` |
| `planned` | `building` (by `claim_task`) |
| `building` | `verifying`, `planned` (by `release_task`) |
| `verifying` | `review`, `building` (gate failed), `needs-you` (manual items, or retries used up) |
| `review` | `needs-you` (merge, decision), `building` (blocking findings), `done` (clean, and the project doesn't ask for merges; v1.1) |
| `needs-you` | `review` (manual checks ticked), `building` (decision), `done` (merged) |

## Events
Reads of event lists (`ProjectState.events`, the stream) return only the kinds the running build knows, so a copy older than the database skips newer kinds instead of failing. Found when kiln's organiser, still on a v1 hived, hit `task.tick`.
`Event` is the JSON in [events](events.md), plus `id` once stored. `Event::validate` rejects: a `ts` not shaped `YYYY-MM-DDTHH:MM:SS[.fff]Z`, an empty `project`, `task.claim`/`task.release`/`task.stage` without `task` (`gate.run` has one only when the branch owns a task), and `data` missing the fields its kind lists (unknown extra fields are kept). `session.start` data decodes `{source?, model?}`, `session.end` `{reason?}`, `agent.*` `{role, model?, id?}`. A test checks the lines the hook scripts actually write. `needs-you` reasons: `manual-check`, `merge`, `decision`, `answer`, `permission`, `gate-exhausted`.

## Board file
`board::parse` reads [the board format](board-format.md): `# Board:`, optional `## Rules` list, `## T<n>: title` sections. Lists (`depends`, `files`) are comma-separated, `none` means empty. `Manual check:` items are flagged `manual`. It fails, with a line number, on an unknown stage or field, a task without `status`, a repeated id, a `depends` on a missing task, or a bad checkbox. Other `##` sections are ignored. `board::render` writes the same format back (`parse(render(b)) == b`).

## MCP tools
v1.1 adds `tick`, `about`/`context` on `ask`, sessions on claims and board sync: [v1.1 plan](v1.1-plan.md).

One `hived --mcp` per session, bound to the project whose `hive.toml` is in its working directory (a worktree counts), so tools take no project. Inputs and outputs are the serde types in `tools.rs`, which become the tools' JSON schemas.

| Tool | Returns | Errors | Events sent |
|---|---|---|---|
| `list_tasks(stage?)` | `[TaskView]` | | |
| `next_ready()` | `[TaskView]`: ready, and no `files` overlap with tasks in building/verifying/review | | |
| `claim_task(id, agent, level, branch)` | `TaskView` (now `building`) | `UnknownTask`, `AlreadyClaimed`, `NotReady`, `FilesOverlap` | `task.claim`, `task.stage` |
| `move_task(id, to, reason?)` | `TaskView` | `UnknownTask`, `BadMove` | `task.stage` (+ `needs-you`) |
| `release_task(id)` | `TaskView` (back to `planned`) | `UnknownTask`, `NotClaimed` | `task.release`, `task.stage` |
| `ask(question, task?, about?, context?)` | `Question`; its task goes to `needs-you`, unless it is in `spec`, `needs-you` or `done` | `UnknownTask` | `question.open` |
| `answer(id, text)` | `Question` | `UnknownQuestion`, `AlreadyAnswered` | `question.answered` |
| `tick(id, item, done?)` | `TaskView` | `UnknownTask`, `UnknownItem` | `task.tick` |
| `roundup()` | `Roundup {counts, ready, open_questions, next_step}` | | |

`TaskView` = the task's fields plus `ready`, `claim {agent, level, branch, session, since}`, `stage_since`, `blocked_reason`. Every tool can also fail with `NoProject` or `Storage`. An error becomes an MCP tool error whose text is the message. Arguments that don't fit a tool's schema also come back as a tool error (not a JSON-RPC `invalid params` error), with text naming the field. Answers are JSON text; there's no structured output yet, because the output types have no schemas.

## HTTP
Binds 127.0.0.1 only, port 7473; `HIVE_PORT` overrides it, matching the hooks. Errors are `{"error": "<message>"}`.

| Route | Answer |
|---|---|
| `GET /` | The [dashboard](components/dashboard.md) |
| `GET /assets/{file}` | The dashboard's CSS and JS. Built into the binary; `HIVED_ASSETS=<dir>` serves them from disk instead, so changes show without rebuilding |
| `POST /events` | Body: one `Event`. `202 {"id": n}`; `400` when it doesn't parse or validate |
| `GET /api/projects` | `[ProjectSummary {name, root, agents_active, counts, needs_you}]` |
| `GET /api/projects/{p}` | `ProjectState {name, root, tasks, agents, needs_you, open_questions, events}` or `404`. `events` = latest 100, oldest first |
| `GET /api/projects/{p}/stream` | Server-sent events: `id: <event id>`, `data: <Event JSON>`; polls `Store::events_after` every 500 ms. Starts after the browser's `Last-Event-ID`, else after `?after=<id>` (a browser can't send `Last-Event-ID` on its first connection), else after the newest event. `404` for an unknown project |

`counts` always has every stage. `needs_you` items: `{reason, task?, question?, detail, since}`, oldest first. The routes read through the `Store` trait; `SqliteStore` (H1) implements it, and H5 wires it into `main.rs` with `http::bind(port)` and `http::serve(listener, store)`. Known gap: a task's timeline only covers the latest 100 events plus what streams in; a per-task events route can fix that later. Imports of `.hive/events.jsonl` skip events already stored (same in every field), so an event that reached both hived and the file is kept once.
