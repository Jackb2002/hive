# hived: the hive server (v1)

[← plan](../../PLAN.md)

**Why:** in v0 each worktree has its own copy of the board and the event log, so parallel sessions can't see each other and there's nothing to show live ([architecture](../architecture.md#the-known-problem-in-v0)).

**What:** one small Rust program per machine, serving every hive project. It holds the board (tasks and the project's rules) and the events. Since T24 it is the only place the board lives: sessions read and change it through the MCP tools, the dashboard through HTTP, and `hived export <project>` prints it as [Markdown](../board-format.md) for reading. Nothing writes a board file into the repo ([contract](../hived-contract.md#the-board-lives-in-hived-t24)).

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
| `tasks` | id, title, [stage](../stages.md), depends, files globs, spec link, done-when |
| `agents` | role, [level](agents.md), model |
| `assignments` | task ↔ agent ↔ session ↔ branch/worktree, start and end times |
| `events` | every [event](../events.md), append-only |
| `questions` | open and answered questions |
| `boards` | each project's rules, intro, and the highest task id given out |

## MCP tools (agents and skills use these)
| Tool | Does |
|---|---|
| `list_tasks(stage?)` | Tasks, optionally filtered by stage |
| `next_ready()` | Ready tasks whose `files` don't overlap anything in progress |
| `claim_task(id, agent, level, branch)` | Atomic: fails if already claimed, not ready, or its files overlap a task in progress. Moves it to `building`; sends `task.claim` |
| `move_task(id, to, reason?)` | Changes stage, checking the move is [allowed](../hived-contract.md#stage-moves) |
| `release_task(id)` | Gives up a claim; the task goes back to `planned` |
| `ask(question, task?)` / `answer(id, text)` | Questions; an open question puts its task in `needs-you`, unless it is in `spec`, `needs-you` or `done` |
| `roundup()` | Status counts, ready tasks, open questions, next step ([roundup](roundup.md)) |
| `add_task(…)` / `edit_task(id, …)` / `remove_task(id)` | Change the board's tasks; hived gives out the ids and never reuses one |
| `get_rules()` / `set_rules(rules, intro?)` | The board's rules and intro |

## HTTP (dashboard and hooks)
| Route | Does |
|---|---|
| `GET /` | The [dashboard](dashboard.md) |
| `POST /events` | Hooks send events here |
| `GET /api/projects`, `GET /api/projects/{p}` | Current state as JSON |
| `GET /api/projects/{p}/stream` | Live stream of events (server-sent events) |
| `POST /api/projects/{p}/tasks`, `PATCH`/`DELETE /api/projects/{p}/tasks/{id}`, `GET`/`PUT /api/projects/{p}/rules` | The dashboard's board editing ([contract](../hived-contract.md#http)) |

Binds to `127.0.0.1` only. No login; it never leaves the machine.

## Contract
Schema, types, stage moves, tool inputs/outputs/errors and JSON shapes: **[hived contract](../hived-contract.md)**. Code: `hived/` (a Cargo project; logic in the library, `hived` binary on top).

## Crates
`tokio`, `axum` (web server and live stream), `rusqlite` (SQLite; [why not sqlx](../hived-contract.md#crates)), `rmcp` (official Rust MCP SDK, added with the MCP server), `serde`/`serde_json`, `anyhow`/`thiserror`, `globset` (file-overlap checks, added with storage).

## Starting it
- **Declared in** `.claude-plugin/plugin.json` (`mcpServers`), not a root `.mcp.json`, so hive's own sessions don't get a second copy.
- **Each session** runs `hived --mcp` in its own folder, bound to the nearest `hive.toml`. It uses the first `hived` it finds: `$HIVED`, then `hived` on `PATH`, then `hived/target/release/hived` in the plugin folder ([install](../install.md#hived-v1)). Outside a hive project every tool answers `NoProject`. The command is a git alias (`git --git-dir=.hive-no-git-dir -c alias.hive-mcp='!…' hive-mcp`): git is on a normal Windows PATH where `sh` isn't, and runs the script in its own shell on every system. The git folder it names doesn't exist on purpose: git then looks for no repository, so it stays in the session's folder and a broken `.git` can't stop hive from starting. The script unsets the `GIT_*` variables git added. Claude Code expands `${…}` in these arguments itself, so the script uses none. Test: `hived/tests/plugin_launch.rs`.
- **Database** at `~/.hive/hive.db`; `HIVE_DB` overrides it. On Windows the home folder is `HOME`, which Git sets for what it starts (hooks and the plugin's hived), else `%USERPROFILE%`; and another case, a junction or a hard link naming that file still counts as the live database (for leaving scratch projects out of it).
- **Web server:** every `--mcp` process tries to serve the dashboard on `HIVE_PORT` (default 7473) and retries every 5 s; one wins, and if its session ends another takes over. Plain `hived` runs only the web server.
- **The newest build serves (T19).** Each hived knows its build: version, git commit (stamped by `hived/build.rs`), build time, the schema it migrates to, and its start time (`GET /api/build`; the dashboard footer shows it). "Newer" means a higher schema, then a later build time. A hived that finds the port held reads the holder's build; if the holder is older it asks it to hand over (`POST /api/handover`, with the token from `~/.hive/token`, so only a hived on the same database can ask). The holder stops serving HTTP: its live streams end, so open dashboards reconnect to the new one. An `--mcp` holder keeps its MCP session; a plain `hived` exits. A hived never asks one as new as itself or newer, and an older plain `hived` started next to a newer one exits with an error. An `--mcp` that handed over takes a free port again only after it has stayed free for three tries (15 s), so a newer one gets it first; it still asks an older holder to hand over. If another older hived binds the port in the gap, the newer one asks that one too. A debug build (`cargo build`, `cargo test`) on the live database never asks, so a dev binary can't take the live dashboard; tests use their own `HIVE_DB`. A hived from before T19 has no hand-over route, so it keeps the port until its session ends.
- **Upgrading:** `hived upgrade` copies the database next to itself (`.hive.db.upgrade-check.<pid>`, removed afterwards), runs the pending migrations on the copy, and refuses with the failing migration's error if one fails, leaving the database and the serving hived as they were. A database at a newer schema than the build knows is refused too. It reads the serving build before touching the database: if this same build (schema, build time and commit) already serves it says so and exits, and if a newer one does it refuses. Then it migrates the database, takes the port from the older hived and serves the web server until a newer one takes it. A holder from before T19 can't hand over, so `upgrade` says so and tries every 5 s until that session ends. `HIVED_TEST_BUILT` overrides the build time in debug builds, for tests only.
- **Imports:** a project's old `.hive/board.md` is imported once when hived starts (the database wins over the file for tasks it already has), then renamed `.hive/board.md.imported`; from then on hived is the board. `.hive/events.jsonl` is imported on every start, skipping events already stored, which catches what the hooks wrote while hived was down.
