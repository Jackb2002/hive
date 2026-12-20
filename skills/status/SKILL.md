---
name: status
description: Summarize the hive board: ready, in progress, blocked, needs you, and what can run in parallel now.
---
First check whether hived is available, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files` says. With hived, the tasks come from `list_tasks` (each has `stage`, `ready`, `claim`, `blocked_reason`, `files` and `done_when`, where `manual` marks a `Manual check:` item), what can start now from `next_ready`, and open questions from `roundup`. Without it, read `.hive/board.md`. Either way the `## Rules` come from `.hive/board.md`.

Report:
- **Needs you:** tasks in `needs-you`, with the unticked `Manual check:` items or the reason, and open questions (with hived).
- **Ready now** (status `planned`, dependencies done; with hived, the `next_ready` list), grouped into sets that can run in parallel: tasks whose `files` globs don't overlap. Tasks ordered by `depends` never compete, so don't compare those.
- **Waiting:** planned tasks whose dependencies aren't done, and on which.
- In progress and in review, with owners (with hived: the claim's branch, agent and level, and since when).
- Blocked, and on what.
- The board's `## Rules`, in one line each.

Without hived, say in the same line as "hived isn't running" that each worktree's board may be out of date until branches are merged. With hived, the board is shared, so say nothing about that.
