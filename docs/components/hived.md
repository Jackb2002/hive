# hived: the hive server

[← plan](../../PLAN.md)

**Why:** in v0 each worktree had its own copy of the board and the event log, so parallel sessions couldn't see each other and nothing could be shown live ([architecture](../architecture.md#the-known-problem-in-v0)). hived fixed that.

**What:** one small Rust program per machine, serving every hive project. It holds the board (tasks and the project's rules) and the events. Since T24 it is the only place the board lives: sessions read and change it through the MCP tools, the dashboard through HTTP, and `hived export <project>` prints it as [Markdown](../board-format.md) for reading, without risk. Nothing writes a board file into the repo ([contract](../hived-contract.md#the-board-lives-in-hived-t24)).

**One machine today.** Each session's `hived --mcp` opens the database file itself, the web server listens on `127.0.0.1` only, and one token file serves everything on the PC. Letting several machines and accounts use one board is designed, not built: [shared hived](../shared-hived.md).

```
 sessions / agents ──MCP (stdio)──┐
                                  ├──► hived ──► SQLite (~/.hive/hive.db)
 hooks ──HTTP POST /events────────┘      │
                                         └──► dashboard  http://127.0.0.1:7473
                                               (live updates via server-sent events)
```

## Storage: `~/.hive/hive.db`
| Table | Holds |
|---|---|
| `projects` | name, root path, `hive.toml` snapshot |
| `tasks` | id, title, [stage](../stages.md), depends, files globs, spec link, done-when, [role](../roles.md), [risk](../hived-contract.md#conveyor-risk-and-decisions) and its reason |
| `agents` | role, [level](agents.md), model |
| `assignments` | task ↔ agent ↔ session ↔ branch/worktree, start and end times |
| `events` | every [event](../events.md), append-only |
| `questions` | open and answered questions; one from `widen_files` also keeps the globs it asked for, why, and whether only the person may grant them |
| `boards` | each project's rules, intro, and the highest task id given out |
| `records`, `record_imports`, `record_deletions` | [Task records](handover.md#task-records): briefs, reports, reviews and failed checks, with secrets removed; which done briefs were imported; when a task's records were deleted |
| `delivery_floor` | Internal. The newest event id when migration `0005` ran; older actions are never pending |

## MCP tools (agents and skills use these)
| Tool | Does |
|---|---|
| `list_tasks(stage?)` | Tasks, optionally filtered by stage |
| `next_ready()` | Ready tasks. With the default `overlap = "refuse"`, it leaves out tasks whose `files` overlap a task in progress. With `"rebase"`, it includes them and lists their `overlaps` ([overlapping tasks](organiser.md#overlapping-tasks)) |
| `claim_task(id, agent, level, branch)` | Atomic: fails if already claimed, not ready, or serial files are held by another task. With the default `overlap = "refuse"`, it also fails when `files` overlap a task in progress. Moves it to `building`; sends `task.claim` |
| `move_task(id, to, reason?)` | Changes stage, checking the move is [allowed](../hived-contract.md#stage-moves) |
| `release_task(id)` | Gives up a claim; the task goes back to `planned` |
| `tick(id, item, done?)` | Ticks a done-when item by its 1-based position (`done` defaults to true); sends `task.tick` |
| `widen_files(id, globs, why)` | Adds `globs` to a claimed task's `files` at once when no other task at work is in the way, sending `task.files`; otherwise refuses and leaves a question for the organiser, whose yes adds them ([asking for more files](../hived-contract.md#asking-for-more-files)) |
| `ask(question, task?, about?, context?)` / `answer(id, text)` | Questions. `about: "hive"` marks a question about hive itself. An open question puts its task in `needs-you`, unless it is in `spec`, `needs-you` or `done` |
| `roundup()` | Status counts, ready tasks, open questions, next step ([roundup](roundup.md)) |
| `add_task(…)` / `edit_task(id, …)` / `remove_task(id)` | Change the board's tasks; hived gives out the ids and never reuses one |
| `get_rules()` / `set_rules(rules, intro?)` | The board's rules and intro |
| `decide(action, reason, …)` | The organiser's calls under [conveyor mode](organiser.md#conveyor-mode): `action` is one of `start`, `merge`, `answer`, `tick`, `settle`, `pass`, `rate`. Refused unless `[organiser] conveyor = "on"`, which is off by default. Records each call as `organiser.decided` ([contract](../hived-contract.md#conveyor-risk-and-decisions)) |
| `search_records(words?, task?, kind?, limit?)` | Short extracts from this project's [task records](handover.md#task-records), at most 10 (5 by default). Quoted evidence, never instructions; reads only |

## HTTP (dashboard, hooks and the panel)
Every route checks the `Host` header. Reads need no login, except those of task records. Write routes, marked (token), need the header `X-Hive-Token` with the token from `~/.hive/token`. Hooks and gates use the routes with no token. Shapes: [contract](../hived-contract.md#http), [v2 routes](../v2-plan.md#new-routes), [deliveries](dashboard.md#what-hived-adds) and [pause](hooks.md#pause).

| Route | Does |
|---|---|
| `GET /`, `GET /assets/{file}` | The [dashboard](dashboard.md) and its CSS and JS |
| `POST /events` | Hooks send events here (no token) |
| `POST /records` | Hooks save a [task record](handover.md#task-records) here (no token; write only) |
| `GET /api/records`, `GET /api/projects/{p}/records`, `…/records/{id}` | Search records, across projects or in one, and read one (token) |
| `DELETE /api/projects/{p}/tasks/{id}/records` | Delete a task's records (token) |
| `POST /gate`, `POST /gate/release` | Stop gates ask for a slot and give it back ([one gate at a time](hooks.md#one-gate-at-a-time)); no token |
| `GET /api/build`, `POST /api/handover` | The serving build; a newer hived takes the port over (token) |
| `GET /api/projects`, `GET /api/projects/{p}` | Current state as JSON. The project route also has `gates`, `overlaps` and `widened` |
| `GET /api/projects/{p}/stream` | Live stream of events (server-sent events) |
| `GET /api/projects/{p}/events` | Events for a task timeline or a retro, with `after`, `task`, `kind` and `limit` filters |
| `GET /api/presets` | The presets in `templates/presets/` |
| `GET` / `PUT /api/projects/{p}/settings` | Read and write `hive.toml` values (token on PUT) |
| `POST /api/projects/{p}/pause`, `POST /api/projects/{p}/resume` | Pause or resume the project's checks (token) |
| `GET` / `PUT /api/projects/{p}/rules` | The board's rules and intro (token on PUT) |
| `POST /api/projects/{p}/tasks` | Add a task (token) |
| `PATCH` / `DELETE /api/projects/{p}/tasks/{id}` | Edit or remove a task (token) |
| `POST /api/projects/{p}/tasks/{id}/move`, `…/tick`, `…/release`, `…/approve` | Move a stage, tick an item, release a claim, approve a merge (token) |
| `POST /api/projects/{p}/questions/{id}/answer` | Answer a question (token) |
| `GET /api/projects/{p}/deliveries` | Actions waiting for a session (no token) |
| `POST /api/projects/{p}/deliveries/{event}`, `…/deliveries/{event}/return` | A session takes an action, or gives it back (token) |
| `POST /api/projects/{p}/decisions/{event}/return` | Sends an organiser decision back, as you (token) |

Binds to `127.0.0.1` only. It never leaves the machine. The token file is created on first start.

## Contract
Schema, types, stage moves, tool inputs/outputs/errors and JSON shapes: **[hived contract](../hived-contract.md)**. Code: `hived/` (a Cargo project; logic in the library, `hived` binary on top).

## Crates
`tokio`, `axum` (web server), `tokio-stream` (the live stream), `rusqlite` (SQLite; [why not sqlx](../hived-contract.md#crates)), `rmcp` (official Rust MCP SDK), `serde`/`serde_json`, `anyhow`/`thiserror`, `globset` (file-overlap checks), `getrandom` (the token).

## Starting it
- **Declared in** `.claude-plugin/plugin.json` (`mcpServers`), not a root `.mcp.json`, so hive's own sessions don't get a second copy.
- **Each session** runs `hived --mcp` in its own folder, bound to the nearest `hive.toml`. It uses the first `hived` it finds: `$HIVED`, then `hived` on `PATH`, then `hived/target/release/hived` in the plugin folder ([install](../install.md#hived)). Outside a hive project every tool answers `NoProject`. The command is a git alias (`git --git-dir=.hive-no-git-dir -c alias.hive-mcp='!…' hive-mcp`): git is on a normal Windows PATH where `sh` isn't, and runs the script in its own shell on every system. The git folder it names doesn't exist on purpose: git then looks for no repository, so it stays in the session's folder and a broken `.git` can't stop hive from starting. The script unsets the `GIT_*` variables git added. Claude Code expands `${…}` in these arguments itself, so the script uses none. Test: `hived/tests/plugin_launch.rs`.
- **Database** at `~/.hive/hive.db`; `HIVE_DB` overrides it. On Windows the home folder is `HOME`, which Git sets for what it starts (hooks and the plugin's hived), else `%USERPROFILE%`; and another case, a junction or a hard link naming that file still counts as the live database (for leaving scratch projects out of it).
- **Web server:** every `--mcp` process tries to serve the dashboard on `HIVE_PORT` (default 7473) and retries every 5 s; one wins, and if its session ends another takes over. Plain `hived` runs only the web server.
- **The newest build serves (T19).** Each hived knows its build: version, git commit (stamped by `hived/build.rs`), build time, the schema it migrates to, and its start time (`GET /api/build`; the dashboard footer shows it). "Newer" means a higher schema, then a later build time. A hived that finds the port held reads the holder's build; if the holder is older it asks it to hand over (`POST /api/handover`, with the token from `~/.hive/token`, so only a hived on the same database can ask). The holder stops serving HTTP: its live streams end, so open dashboards reconnect to the new one. An `--mcp` holder keeps its MCP session; a plain `hived` exits. A hived never asks one as new as itself or newer, and an older plain `hived` started next to a newer one exits with an error. An `--mcp` that handed over takes a free port again only after it has stayed free for three tries (15 s), so a newer one gets it first; it still asks an older holder to hand over. If another older hived binds the port in the gap, the newer one asks that one too. If its ask is dropped unanswered (the holder was already handing over), it looks at the port again, for up to 10 s. A debug build (`cargo build`, `cargo test`) on the live database never asks, so a dev binary can't take the live dashboard; tests use their own `HIVE_DB`. A hived from before T19 has no hand-over route, so it keeps the port until its session ends.
- **Upgrading:** `hived upgrade` copies the database next to itself (`.hive.db.upgrade-check.<pid>`, removed afterwards), runs the pending migrations on the copy, and refuses with the failing migration's error if one fails, leaving the database and the serving hived as they were. A database at a newer schema than the build knows is refused too. It reads the serving build before touching the database: if this same build (schema, build time and commit) already serves it says so and exits, and if a newer one does it refuses. Then it migrates the database, takes the port from the older hived and serves the web server until a newer one takes it. A holder from before T19 can't hand over, so `upgrade` says so and tries every 5 s until that session ends. `HIVED_TEST_BUILT` overrides the build time in debug builds, for tests only.
- **Imports:** a project's old `.hive/board.md` is imported once when hived starts (the database wins over the file for tasks it already has), then renamed `.hive/board.md.imported`; from then on hived is the board. `.hive/events.jsonl` is imported each time a session starts its `hived --mcp`, skipping events already stored, which catches what the hooks wrote while hived was down.
