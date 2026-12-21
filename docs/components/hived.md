# hived: the hive server (v1)

[← plan](../../PLAN.md)

**Why:** in v0 each worktree has its own copy of the board and the event log, so parallel sessions can't see each other and there's nothing to show live ([architecture](../architecture.md#the-known-problem-in-v0)).

**What:** one small Rust program per machine, serving every hive project. It replaces the Markdown board as the source of truth, and still writes `.hive/board.md` so people and agents can read it.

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

## HTTP (dashboard and hooks)
| Route | Does |
|---|---|
| `GET /` | The [dashboard](dashboard.md) |
| `POST /events` | Hooks send events here |
| `GET /api/projects`, `GET /api/projects/{p}` | Current state as JSON |
| `GET /api/projects/{p}/stream` | Live stream of events (server-sent events) |

Binds to `127.0.0.1` only. No login; it never leaves the machine.

## Contract
Schema, types, stage moves, tool inputs/outputs/errors and JSON shapes: **[hived contract](../hived-contract.md)**. Code: `hived/` (a Cargo project; logic in the library, `hived` binary on top).

## Crates
`tokio`, `axum` (web server and live stream), `rusqlite` (SQLite; [why not sqlx](../hived-contract.md#crates)), `rmcp` (official Rust MCP SDK, added with the MCP server), `serde`/`serde_json`, `anyhow`/`thiserror`, `globset` (file-overlap checks, added with storage).

## Starting it
- **Declared in** `.claude-plugin/plugin.json` (`mcpServers`), not a root `.mcp.json`, so hive's own sessions don't get a second copy.
- **Each session** runs `hived --mcp` in its own folder, bound to the nearest `hive.toml`. It uses the first `hived` it finds: `$HIVED`, then `hived` on `PATH`, then `hived/target/release/hived` in the plugin folder ([install](../install.md#hived-v1)). Outside a hive project every tool answers `NoProject`.
- **Database** at `~/.hive/hive.db`; `HIVE_DB` overrides it.
- **Web server:** every `--mcp` process tries to serve the dashboard on `HIVE_PORT` (default 7473) and retries every 5 s; one wins, and if its session ends another takes over. Plain `hived` runs only the web server.
- **Imports:** a project's `.hive/board.md` is imported once, while hived has no tasks for it; from then on hived is the board. `.hive/events.jsonl` is imported on every start, skipping events already stored, which catches what the hooks wrote while hived was down.
