# Skills

[← plan](../../PLAN.md)

| Skill | Input | Does | Output |
|---|---|---|---|
| `/hive:plan` | `project.spec` from `hive.toml` | Runs the planner agent: contract tasks first, then tasks that can run in parallel with no overlapping `files` | Tasks on hived's board (`add_task`, `edit_task`, `remove_task`) and its rules (`set_rules`) |
| `/hive:build [T<n>]` | A task id; none claims the next ready task | Claims the task (hived checks dependencies and file overlap) on the task's own worktree branch, hands it to the implementer, ticks `done-when` items as they're met | Code on the task's branch; task → `review`, or `needs-you` while manual checks are unticked |
| `/hive:review` | Current branch | Runs reviewer and tester agents on the diff against the main branch, sorts findings by severity | Findings list; fixes on request; task → `building` (blocking findings) or `needs-you` (merge) |
| `/hive:roundup` | none | Builds the project summary from its docs, board, questions and git ([details](roundup.md)) | `ROUNDUP.md`; optionally a published page |
| `/hive:ask <question>` | A question | Records something you're unsure about | A question in hived (`ask`) |
| `/hive:handover [focus]` | Optional task id, milestone or area | Writes a brief for a new session from the docs, board, questions, git and this conversation ([details](handover.md)) | `docs/handovers/<focus>.md` |
| `/hive:status` | none | Reads the board (`list_tasks`): what's ready, in progress, blocked, and what can start in parallel | Summary in chat |

Source: `skills/<name>/SKILL.md`.

## hive needs hived
Skills and agents follow this rule; they link here instead of repeating it.

The board (tasks and the project's rules) lives only in [hived](hived.md)'s database ([contract](../hived-contract.md#the-board-lives-in-hived-t24)). There is no board file to fall back to: hive needs hived.

**The tools** are the `hive` MCP server's: `list_tasks`, `next_ready`, `claim_task`, `move_task`, `release_task`, `tick`, `ask`, `answer`, `roundup`, and for changing the board `add_task`, `edit_task`, `remove_task`, `get_rules`, `set_rules` ([contract](../hived-contract.md#mcp-tools)). They show as `mcp__plugin_hive_hive__<tool>` (from the plugin) or `mcp__hive__<tool>` (from a project `.mcp.json`), and may be deferred: load them with tool search `select:mcp__plugin_hive_hive__list_tasks,…` (or the `mcp__hive__` names). Check once, at the start of a command: make one read, `list_tasks` (or `roundup` for `/hive:roundup`).

**When they're missing**, the session reports the `hive` server failed, or that first call fails with `no hive project here` (`NoProject`) or `storage: …` (`Storage`), the command says in one line `hive needs hived: the hive MCP server isn't connected; see docs/install.md` (with the error's text, if there was one) and stops. Skills that don't touch the board (`/hive:pause`, `/hive:resume`) work without it.

**Working with the board:**
- Read tasks, stages, claims and ticks from `list_tasks`, and the board's rules from `get_rules` (`{intro, rules}`).
- Change task definitions with `add_task`, `edit_task` and `remove_task`, and the rules with `set_rules`. hived gives out task ids; callers never choose one. Stages move only through `claim_task`, `move_task` and `release_task`, ticks only through `tick`.
- People change the board from the [dashboard](dashboard.md) (New task, Edit task, Rules) or by asking a session to. `hived export <project>` prints the board as [Markdown](../board-format.md) for reading or pasting; nothing writes it into the repo, and nobody edits a board file.
- Don't run `scripts/event.sh` for `task.*`, `rules.changed`, `needs-you`, `question.open` or `question.answered`: the tools send those.
- A tool error is the answer, not an obstacle: report its text (`T3 is already claimed by t3-x`, ``T4 is not ready: it is `planned`, waiting on T1``, `T5 touches the same files as T2 in progress`, ``can't move T3 from `planned` to `review` ``) and stop. Never work around one by picking another task or retrying.
- If a tool fails mid-command with `storage: …`, stop and say what was done so far.

## Later
- `/hive:merge`: merge a reviewed branch, re-run the gates, mark the task done.
- `/hive:retro`: draft a [lessons](../lessons.md) entry from the session.
