---
name: handover
description: Write a ready-to-paste brief for a new Claude Code session (a parallel worktree, a fresh context, or another person), from the project's docs, board, questions and git state. Optional focus, e.g. /hive:handover T3 or /hive:handover kiln.
---
Format: `${CLAUDE_PLUGIN_ROOT}/docs/components/handover.md`. Follow its sections and length.

1. Work out the focus from the argument: a task id, a milestone, an area, or (if none) the whole project.
2. Read the master doc (`project.spec` in `hive.toml`, else `PLAN.md` or `README.md`), the board and questions (with hived, `list_tasks` and `roundup`, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files` says; else `.hive/board.md` and `.hive/questions.md`), `git status --short` and `git log --oneline -10`. For a task id, also read its spec link.
3. If this conversation produced decisions or findings that aren't in any doc yet, write them into the right doc first (or record them as questions, as `/hive:ask` does), so the handover can link to them instead of holding them.
4. Write `docs/handovers/<focus>.md`. Begin with one line saying which folder the new session should be opened on. Be specific: real paths, real commands, and where the new session must stop and ask.
5. Link it from the master doc if it isn't already.
6. Reply with the file path and a one-line summary. Don't paste the whole brief into the chat unless asked.
