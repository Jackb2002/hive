# Skills

[← plan](../../PLAN.md)

| Skill | Input | Does | Output |
|---|---|---|---|
| `/hive:plan` | `project.spec` from `hive.toml` | Runs the planner agent: contract tasks first, then tasks that can run in parallel with no overlapping `files` | Tasks on hived's board (`add_task`, `edit_task`, `remove_task`) and its rules (`set_rules`) |
| `/hive:build [T<n>]` | A task id; none claims the next ready task | Claims the task (hived checks dependencies, file overlap and serial files) on the task's own worktree branch, then hands it to the agent for the task's role (implementer by default), and ticks the `done-when` items it reports as met | Code on the task's branch; task → `review`, or `needs-you` while manual checks are unticked |
| `/hive:review` | Current branch | Runs the reviewer agent, and the tester in the [full process](../stages.md#two-processes), on the diff against the main branch, sorts findings by severity | Findings list; fixes on request (light: `medium` and above, unasked); task → `building` (blocking findings) or `needs-you` (merge) |
| `/hive:merge [T<n>]` | A task id; none merges every task ready to merge | Merges reviewed branches into the main checkout one at a time, serial-file tasks first. Rebases each branch, re-runs the checks on main, marks the task `done`. It merges the tasks you approved; with `[workflow] needs_you` set to `failures` or `manual-checks`, clean reviews merge without approval too | Local merges; task → `done`. Never pushes |
| `/hive:organise [start T<n>… \| report \| merge [T<n>]]` | none, or a form | Runs the project as its organiser session: starts one child session per ready task in its own worktree, applies children's reports, merges in order, archives merged children ([details](organiser.md)) | Child sessions; merges; the needs-you queue. With `[organiser] conveyor = "on"`, it also starts, merges and archives what `autonomy` allows, without asking ([conveyor](organiser.md#conveyor-mode)) |
| `/hive:roundup` | none | Builds the project summary from its docs, board, questions and git ([details](roundup.md)) | `ROUNDUP.md`; optionally a published page |
| `/hive:ask <question>` | A question | Records something you're unsure about | A question in hived (`ask`) |
| `/hive:handover [T<n> or focus]` | A task id, or an optional focus: a milestone or area | With a task id, writes the child brief the organiser starts that task's session with. Otherwise writes a brief for a new session from the docs, board, questions, git and this conversation ([details](handover.md)) | `.hive/briefs/T<n>.md`, or `docs/handovers/<focus>.md` |
| `/hive:retro [start]` | Optional start: a date or UTC time | Writes a short retro of a run from its events: time in each stage, gate attempts, findings, waiting on you, friction with hive | `.hive/retro-<date>.md`, plus proposed lessons. It doesn't write `lessons.md` |
| `/hive:status` | none | Reads the board (`list_tasks`): what's ready, in progress, blocked, and what can start in parallel | Summary in chat |
| `/hive:pause` | none | Turns this project's checks off: the stop gates skip `on_stop`, `/hive:build` won't start, `/hive:organise` starts no child. Works without hived | The pause switch (see [hooks](hooks.md#pause)) |
| `/hive:resume` | none | Turns the checks back on for this project. Works without hived | The pause switch cleared |

Source: `skills/<name>/SKILL.md`.

## hive needs hived
Skills and agents follow this rule; they link here instead of repeating it.

The board (tasks and the project's rules) lives only in [hived](hived.md)'s database ([contract](../hived-contract.md#the-board-lives-in-hived-t24)). There is no board file to fall back to: hive needs hived.

**The tools** are the `hive` MCP server's: `list_tasks`, `next_ready`, `claim_task`, `move_task`, `release_task`, `tick`, `ask`, `answer`, `roundup`, and for changing the board `add_task`, `edit_task`, `remove_task`, `get_rules`, `set_rules`, and `widen_files` (asking for more files) and `decide` (the organiser's calls under conveyor) ([contract](../hived-contract.md#mcp-tools)). They show as `mcp__plugin_hive_hive__<tool>` (from the plugin) or `mcp__hive__<tool>` (from a project `.mcp.json`), and may be deferred: load them with tool search `select:mcp__plugin_hive_hive__list_tasks,…` (or the `mcp__hive__` names). Check once, at the start of a command: make one read, `list_tasks` (or `roundup` for `/hive:roundup`).

**When they're missing**, the session reports the `hive` server failed, or that first call fails with `no hive project here` (`NoProject`) or `storage: …` (`Storage`), the command says in one line `hive needs hived: the hive MCP server isn't connected; see docs/install.md` (with the error's text, if there was one) and stops. Skills that don't touch the board (`/hive:pause`, `/hive:resume`) work without it.

**Working with the board:**
- Read tasks, stages, claims and ticks from `list_tasks`, and the board's rules from `get_rules` (`{intro, rules}`). `next_ready` and `claim_task` follow the project's `[organiser] overlap` setting ([overlapping tasks](organiser.md#overlapping-tasks)).
- Change task definitions with `add_task`, `edit_task` and `remove_task`, and the rules with `set_rules`. hived gives out task ids; callers never choose one. Stages move only through `claim_task`, `move_task` and `release_task`, ticks only through `tick`.
- People change the board from the [dashboard](dashboard.md) (New task, Edit task, Rules) or by asking a session to. `hived export <project>` prints the board as [Markdown](../board-format.md) for reading or pasting, without risk; nothing writes it into the repo, and nobody edits a board file.
- **Risk:** a task's `risk` is `low`, `medium`, `high` or none, and hive rates it. `add_task` and `edit_task` can set it with a `risk_reason`; with conveyor on, a level needs that reason. A session building a task can't rate it. Only the organiser's `decide`, which needs conveyor on, lowers a level ([rules](../hived-contract.md#conveyor-risk-and-decisions)). Conveyor is off by default.
- Don't run `scripts/event.sh` for `task.*`, `rules.changed`, `needs-you`, `question.open`, `question.answered` or `organiser.decided`: the tools send those.
- A tool error is the answer, not an obstacle: report its text (`T3 is already claimed by t3-x`, ``T4 is not ready: it is `planned`, waiting on T1``, `T5 touches the same files as T2 in progress`, ``can't move T3 from `planned` to `review` ``) and stop. Never work around one by picking another task or retrying.
- If a tool fails mid-command with `storage: …`, stop and say what was done so far.
