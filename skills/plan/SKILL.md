---
name: plan
description: Turn this project's spec into a hive task board (.hive/board.md) using the planner agent. Use when starting a project or re-planning.
---
1. Check `hive.toml` exists in the project root. If not, offer to copy `${CLAUDE_PLUGIN_ROOT}/templates/hive.toml` and stop. If it has no `serial_files` but the project has dependency manifests or lock files, suggest adding them. If `.gitignore` doesn't list `.hive/events.jsonl`, offer to add it (a local log).
2. Check whether hived is available (`${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files`). With hived, the board is `.hive/board.md` in the main checkout: if this session is in a task worktree, stop and say to run `/hive:plan` there. If the board exists, ask whether to replace it or add to it. Never silently drop tasks past `planned`, and keep existing tasks' ids, `status` and `owner` (hived matches tasks by id, owns their state, and never deletes one that leaves the file).
3. Read `${CLAUDE_PLUGIN_ROOT}/docs/board-format.md` and run the `planner` agent with it.
4. With hived, the planner still writes only the file; hived picks it up within a few seconds. Wait about 5 seconds, then check with `list_tasks` that the new and changed tasks are there. If they still aren't after a second try, hived may have failed to parse the file: say so, and don't start building until they show up.
5. Show the board summary: board rules, contract tasks, what can run in parallel, which tasks have manual checks, and any spec gaps the planner flagged. Ask the user to approve the board before any building starts.
