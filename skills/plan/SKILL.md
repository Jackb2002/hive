---
name: plan
description: Turn this project's spec into a hive task board (.hive/board.md) using the planner agent. Use when starting a project or re-planning.
---
1. Check `hive.toml` exists in the project root. If not, offer to copy `${CLAUDE_PLUGIN_ROOT}/templates/hive.toml` and stop. If it has no `serial_files` but the project has dependency manifests or lock files, suggest adding them. If `.gitignore` doesn't list `.hive/events.jsonl`, offer to add it (a local log).
2. If `.hive/board.md` exists, ask whether to replace it or add to it. Never silently drop tasks past `planned`. (With hived, its `list_tasks` has the current stages and claims; the file may lag.)
3. Read `${CLAUDE_PLUGIN_ROOT}/docs/board-format.md` and run the `planner` agent with it.
4. If hived is available (`${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files`), it picks up `.hive/board.md` from there: the planner still writes only the file. Check with `list_tasks` that the board's tasks are there; if they aren't (for example a re-plan of a project hived already holds), tell the user hived hasn't picked up the new board yet, and don't start building until it has.
5. Show the board summary: board rules, contract tasks, what can run in parallel, which tasks have manual checks, and any spec gaps the planner flagged. Ask the user to approve the board before any building starts.
