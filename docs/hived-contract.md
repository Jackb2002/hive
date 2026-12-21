# Contract: hived

[← hived](components/hived.md)

The interfaces of [hived](components/hived.md) that v1's build tasks code against. The code in `hived/` is the source of truth; this page says where to look and what each part promises. **Changing any of it is a breaking change** ([rules](rules.md)).

## Code layout
| File | Holds |
|---|---|
| `hived/migrations/0001_init.sql` | The SQLite schema; later migrations: `0002` `task.tick`, `0003` `merge.approved` and `settings.changed`, `0004` `tasks.role`, `0005` `action.delivered`, `0006` `project.paused`/`project.resumed`, `0007` `start.requested`, `0008` the `boards` table and `task.added`, `task.edited`, `task.removed`, `rules.changed` |
| `hived/src/db.rs` | Opening `~/.hive/hive.db` (or `$HIVE_DB`), WAL, running migrations |
| `hived/src/model.rs` | `Stage`, `Level`, `Task`, `CheckItem`, `Question`; the stage-move table |
| `hived/src/event.rs` | `Event`, `EventKind`, typed `data` per kind, `Event::validate` |
| `hived/src/board.rs` | Board Markdown: `parse` (the one-time import) and `render` (`hived export`) |
| `hived/src/tools.rs` | `HiveTools`: the MCP tools' inputs, outputs and errors |
| `hived/src/http.rs` | Routes, JSON shapes, and the `Store` trait the routes read through |
| `hived/src/main.rs` | `hived` (web server only), `hived --mcp` (MCP over stdio, plus the web server if the port is free) and `hived export <project>` |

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
| `boards` | `project` | The project's `intro`, `rules` (JSON list) and `last_id` ([board](#the-board-lives-in-hived-t24)) |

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

## The board lives in hived (T24)
The board (tasks and the project's rules) is held only in the database. The [MCP tools](#mcp-tools) are the way in and out for sessions, the [HTTP routes](#http) for the dashboard and the app. No process reads or writes `.hive/board.md` any more, apart from the one-time import below; nothing writes a board file into a repo.

**Rules** are a `boards` row per project (migration `0008`): `intro` (free text shown above the rules: the old file's preamble and any sections it didn't know), `rules` (JSON list of one-line rules), `last_id` (the highest task number ever given out, so removed ids are never reused), `imported_from` and `imported_at`. A project with no row has no intro and no rules.

**Task ids** are `T<n>`, given out by `add_task`: one more than the highest of `last_id` and every task number on the board. Callers never choose an id.

**One-time import.** When a `hived` starts (`--mcp` for its project, plain `hived` for every registered one), a `.hive/board.md` in the project's main checkout is imported once and then renamed `.hive/board.md.imported` (`.imported-2`, … if that name is taken):
- in one `BEGIN IMMEDIATE` transaction, re-reading the file under the lock;
- **the database wins** over the file for anything it already has: tasks hived has are left exactly as they are (definition, stage, claim, ticks); tasks only the file has are added as the file states them (stage, owner as an `imported` claim, ticks), as `import_board` did, except a task whose number is at or below `last_id`: hived had it and it was removed, so it is left out (reported as skipped) and a file that comes back can't bring it back; a new task in the file that depends on a skipped one makes the file refused;
- the file's `## Rules` and its intro (preamble plus unknown `##` sections, in order) are taken only when the project has no rules and no intro yet;
- `last_id` becomes at least the highest task number in the file;
- no events are sent (as before for imports); a file that doesn't parse, or whose `depends` name the task itself or make a cycle, is reported on stderr and left alone, so nothing is renamed until it's fixed;
- if the rename fails after the import committed, that is reported and the file stays; the next start adds nothing twice;
- two processes racing both do the import safely: the second finds every task already there and the file already gone.

**Export.** `hived export <project>` prints the board as [Markdown](board-format.md) on stdout: `# Board:`, the intro, `## Rules`, then each task in board order with its stage, depends, owner (the claim's branch), role, files, spec and done-when ticks. For reading or pasting; nothing writes it to a file. Unknown project: exit 1 with a message.

**Hooks** no longer look up a branch's task in the board file. An event posted with a `branch` and no `task` gets the task whose open claim is on that branch (same project), when there is one; this happens before the event is checked, so `task.stage` and the other kinds that need a task can come with only a branch. Lines imported from an old `events.jsonl` get the task whose claim on that branch was open at the event's `ts`.

`hived/src/board.rs` stays: `parse` reads a board file for the import, `render_keeping` writes the export.

## MCP tools
v1.1 added `tick`, `about`/`context` on `ask` and sessions on claims ([v1.1 plan](v1.1-plan.md)); its two-way board sync is gone since T24. T24 adds the tools that change the board.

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
| `add_task(title, spec, files, done_when, depends?, role?, stage?)` | `TaskView` of the new task, id `T<n>` | `BadTask` | `task.added {title}` |
| `edit_task(id, title?, spec?, files?, done_when?, depends?, role?)` | `TaskView` | `UnknownTask`, `BadTask`, `FilesOverlap` | `task.edited {fields}` (none when nothing changed) |
| `remove_task(id)` | `TaskView` as it was | `UnknownTask`, `CantRemove` | `task.removed {title}` |
| `get_rules()` | `BoardRules {intro, rules}` | | |
| `set_rules(rules, intro?)` | `BoardRules` | `BadTask` | `rules.changed {count}` |

**Changing the board.** `add_task`'s `stage` is `backlog`, `spec` or `planned` (the default); `depends` must name tasks on the board and may not make a cycle; `title` and each done-when item must be one non-empty line (an item starting `Manual check:` is a manual item); `spec` and each `files` pattern must be one line, its braces must balance, and it may have a comma only inside `{…}` (the export writes them as one comma list); `role` defaults to none (the Developer). `edit_task` changes only the fields given; `role: null` clears the role. A new `done_when` replaces the list, and an item whose text matches an old item keeps its tick (each old item lends its tick once). While the task is claimed its worker ticks by number, so every old item must stay at its position (new items go after the last; `BadTask` otherwise). A changed `files` or `depends` on a claimed or in-progress task is checked as `claim_task` checks it (`FilesOverlap`). Neither touches the stage, the claim or the ticks of other items: stages move only through `claim_task`, `move_task` and `release_task`, ticks only through `tick`, exactly as before. `remove_task` deletes a task that is `backlog`, `spec`, `planned`, `blocked` or `done`, unclaimed, and that no other task depends on and that has no open question (`CantRemove` says which of these failed); its id is never given out again. `set_rules` replaces the rules (one line each; blank ones dropped) and, when given, the intro, which may not contain a line that reads as a board heading (`# Board:`, `## Rules`, `## T<n>: …`). Every change is one transaction with its event; the event's `agent` is none, or `you` from the dashboard (an edit isn't the claimed agent's doing).

`TaskView` = the task's fields plus `ready`, `claim {agent, level, branch, session, since}`, `stage_since`, `blocked_reason`. Every tool can also fail with `NoProject` or `Storage`. An error becomes an MCP tool error whose text is the message. Arguments that don't fit a tool's schema also come back as a tool error (not a JSON-RPC `invalid params` error), with text naming the field. Answers are JSON text; there's no structured output yet, because the output types have no schemas.

## HTTP
Binds 127.0.0.1 only, port 7473; `HIVE_PORT` overrides it, matching the hooks. Errors are `{"error": "<message>"}`.

| Route | Answer |
|---|---|
| `GET /` | The [dashboard](components/dashboard.md) |
| `GET /assets/{file}` | The dashboard's CSS and JS. Built into the binary; `HIVED_ASSETS=<dir>` serves them from disk instead, so changes show without rebuilding |
| `POST /events` | Body: one `Event`. `202 {"id": n}`; `400` when it doesn't parse or validate |
| `GET /api/projects` | `[ProjectSummary {name, root, agents_active, counts, needs_you}]` |
| `GET /api/build` | `Build {version, commit, built, schema, started, pid}`: the serving hived (T19). `built` is Unix seconds, `started` a timestamp; the dashboard footer shows it |
| `POST /api/handover` | Body: the asking hived's `Build`. If it is newer (higher `schema`, then later `built`), `200 {"handed_over": true, "from": Build}` and this web server stops (streams end; an `--mcp` keeps its MCP session, a plain `hived` exits); else `409` and nothing changes. Token. [Starting it](components/hived.md#starting-it) |
| `GET /api/projects/{p}` | `ProjectState {name, root, tasks, rules, agents, needs_you, open_questions, events}` (`rules` is `BoardRules`) or `404`. `events` = latest 100, oldest first |
| `GET /api/projects/{p}/rules` | `BoardRules {intro, rules}` |
| `PUT /api/projects/{p}/rules` | Body `{rules, intro?}`: `set_rules` as you. Token |
| `POST /api/projects/{p}/tasks` | Body as `add_task`: the new `TaskView`. Token |
| `PATCH /api/projects/{p}/tasks/{id}` | Body as `edit_task` without `id`: `TaskView`. Token |
| `DELETE /api/projects/{p}/tasks/{id}` | `remove_task` as you: the removed `TaskView`. Token |
| `GET /api/projects/{p}/stream` | Server-sent events: `id: <event id>`, `data: <Event JSON>`; polls `Store::events_after` every 500 ms. Starts after the browser's `Last-Event-ID`, else after `?after=<id>` (a browser can't send `Last-Event-ID` on its first connection), else after the newest event. `404` for an unknown project |

`counts` always has every stage. `needs_you` items: `{reason, task?, question?, detail, since}`, oldest first. The routes read through the `Store` trait; `SqliteStore` (H1) implements it, and H5 wires it into `main.rs` with `http::bind(port)` and `http::serve(listener, store)`. Known gap: a task's timeline only covers the latest 100 events plus what streams in; a per-task events route can fix that later. Write-route errors: `400` `BadTask`, `404` unknown task, `409` `CantRemove`. Imports of `.hive/events.jsonl` skip events already stored (same in every field), so an event that reached both hived and the file is kept once.
