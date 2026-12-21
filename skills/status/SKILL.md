---
name: status
description: Summarize the hive board: ready, in progress, blocked, needs you, and what can run in parallel now.
---
First check hive's tools, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hive-needs-hived` says; without them, say `hive needs hived` in one line and stop. The tasks come from `list_tasks` (each has `stage`, `ready`, `claim`, `blocked_reason`, `files` and `done_when`, where `manual` marks a `Manual check:` item), what can start now from `next_ready`, open questions from `roundup`, and the board's rules from `get_rules`.

Report:
- **Needs you:** tasks in `needs-you`, with the unticked `Manual check:` items or the reason, and open questions.
- **Ready now** (the `next_ready` list: `planned`, dependencies done), grouped into sets that can run in parallel: tasks whose `files` globs don't overlap. Tasks ordered by `depends` never compete, so don't compare those.
- **Waiting:** planned tasks whose dependencies aren't done, and on which.
- In progress and in review, with owners (the claim's branch, agent and level, and since when).
- Blocked, and on what.
- The board's rules, in one line each.
