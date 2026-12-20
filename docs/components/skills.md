# Skills

[← plan](../../PLAN.md)

| Skill | Input | Does | Output |
|---|---|---|---|
| `/hive:plan` | `project.spec` from `hive.toml` | Runs the planner agent: contract tasks first, then tasks that can run in parallel with no overlapping `files` | `.hive/board.md` in the main checkout (hived syncs it) |
| `/hive:build [T<n>]` | A task id; with hived, none claims the next ready task | Claims the task (checks dependencies are done), creates the task's branch if on main, hands it to the implementer, ticks `done-when` items as they're met | Code on the task's branch; task → `review`, or `needs-you` while manual checks are unticked |
| `/hive:review` | Current branch | Runs reviewer and tester agents on the diff against the main branch, sorts findings by severity | Findings list; fixes on request; with hived, task → `building` (blocking findings) or `needs-you` (merge) |
| `/hive:roundup` | none | Builds the project summary from its docs, board, questions and git ([details](roundup.md)) | `ROUNDUP.md`; optionally a published page |
| `/hive:ask <question>` | A question | Records something you're unsure about | hived's `ask`, else an entry in `.hive/questions.md` |
| `/hive:handover [focus]` | Optional task id, milestone or area | Writes a brief for a new session from the docs, board, questions, git and this conversation ([details](handover.md)) | `docs/handovers/<focus>.md` |
| `/hive:status` | none | Reads the board (`list_tasks` with hived): what's ready, in progress, blocked, and what can start in parallel | Summary in chat |

Source: `skills/<name>/SKILL.md`.

## hived or the files
Skills and agents follow this rule; they link here instead of repeating it.

**hived is available** when the session has the `hive` MCP server's tools: `list_tasks`, `next_ready`, `claim_task`, `move_task`, `release_task`, `tick`, `ask`, `answer`, `roundup` ([contract](../hived-contract.md#mcp-tools), [v1.1](../v1.1-plan.md#new-and-changed-tools-f1-f3-f4)). They show as `mcp__plugin_hive_hive__<tool>` (from the plugin) or `mcp__hive__<tool>` (from a project `.mcp.json`), and may be deferred: load them with tool search `select:mcp__plugin_hive_hive__list_tasks,…` (or the `mcp__hive__` names). Check once, at the start of a command: if the tools are there, make one read, `list_tasks` (or `roundup` for `/hive:roundup`); if they aren't, or the session reports the `hive` server failed, go straight to the files.

**It is not available** when those tools are missing, the server failed to connect, or that first call fails with `no hive project here` (`NoProject`) or `storage: …` (`Storage`). Then the command works from `.hive/board.md` and `.hive/questions.md` exactly as in v0, and says once, in one line, that hived isn't running (merged with any v0 reminder about worktree boards being out of date).

**While hived is available:**
- **The board file is a two-way mirror.** `.hive/board.md` in the project's main checkout (not a task worktree) and hived sync every 2 seconds ([board sync](../v1.1-plan.md#board-sync-f2-f5)). The file owns task definitions: people and `/hive:plan` add and edit tasks (title, `depends`, `files`, `spec`, done-when text) there, and hived picks them up within a few seconds. hived owns state: stage, claims, blocked reason and ticks go through the tools, and hived writes them back to the file. Branches never edit `.hive/board.md`; the organiser commits the main checkout's copy. The main checkout stays on the main branch and every task runs in its own worktree: hived pauses the mirror (and logs why) while the main checkout is on any other branch.
- Read tasks, stages, claims and ticks from `list_tasks`. Read the board's `## Rules` from `.hive/board.md` (hived doesn't store them).
- Don't run `scripts/event.sh` for `task.claim`, `task.release`, `task.stage`, `task.tick`, `needs-you`, `question.open` or `question.answered`: the tools send those.
- A tool error is the answer, not an obstacle: report its text (`T3 is already claimed by t3-x`, ``T4 is not ready: it is `planned`, waiting on T1``, `T5 touches the same files as T2 in progress`, ``can't move T3 from `planned` to `review` ``) and stop. Never work around one by editing the board file, picking another task, or retrying.
- Don't switch to the files halfway through a command. If a tool fails mid-command with `storage: …`, stop and say what was done so far.

## Later
- `/hive:merge`: merge a reviewed branch, re-run the gates, mark the task done.
- `/hive:retro`: draft a [lessons](../lessons.md) entry from the session.
