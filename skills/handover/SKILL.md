---
name: handover
description: Write a ready-to-paste brief for a new Claude Code session (a parallel worktree, a fresh context, or another person), from the project's docs, board, questions and git state. With a task id (/hive:handover T3) writes the child brief an organiser starts a task session with; otherwise an optional focus, e.g. /hive:handover M2 or /hive:handover kiln.
---
Format: `${CLAUDE_PLUGIN_ROOT}/docs/components/handover.md`. Follow its sections and length. First check hive's tools, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hive-needs-hived` says; without them, say `hive needs hived` in one line and stop.

## With a task id: the child brief
The brief is the child session's whole start: it must stand alone. Form: `${CLAUDE_PLUGIN_ROOT}/docs/components/handover.md#child-brief`.

1. Read the task from `list_tasks` (its `title`, `depends`, `files`, `spec`, `done_when`, stage, `risk`, `asks`). Stop if it doesn't exist or is `done`. Say so (but still write the brief) if it isn't ready: not `planned`, or a dependency isn't `done`.
2. Read the board's rules with `get_rules` (`{intro, rules}`), `project.name`, `project.serial_files` and `[checks]` from `hive.toml`, the task's `spec` section (check the anchor exists; if it doesn't, say so in the brief rather than guessing), the default branch (`origin/HEAD`, else `main`, else `master`) with its head commit, and the project's git common dir: `git -C "<root>" rev-parse --path-format=absolute --git-common-dir`, where `<root>` is the project root as `/hive:organise` defines it (the folder holding the project's `hive.toml`, symlinks resolved; not this session's folder, if that differs).
3. Write `<root>/.hive/briefs/T<n>.md` in the form's sections, in order, filling every one with real values: the session name, the repo check first under **Where you are** with the real common dir from step 2, the task copied out in full (done-when items word for word, `Manual check:` prefixes kept), one line for the [process](${CLAUDE_PLUGIN_ROOT}/docs/stages.md#two-processes) (`Risk <level or none>: light process` or `full process`; a diff on the always-ask list makes it full), the board's rules copied in (each rule word for word). If a `<root>/.hive/briefs/design-T*.md` note names the task, add to **The task** its settled decision and the task's kept, changed and dropped list; if it isn't settled yet, say the design is in question, and still write the brief. Don't commit it and don't link it from the master doc. Then keep it as the task's [record](${CLAUDE_PLUGIN_ROOT}/docs/components/handover.md#task-records): `CLAUDE_PROJECT_DIR="<root>" bash "${CLAUDE_PLUGIN_ROOT}/scripts/event.sh" record brief T<n> "<root>/.hive/briefs/T<n>.md"`. Do this again whenever you change the brief. If it isn't saved, carry on and say its line.
4. Reply with the path and the session name. Don't paste the brief into the chat unless asked; `/hive:organise start` reads the file.

## Any other focus: the session handover
1. Work out the focus from the argument: a milestone, an area, or (if none) the whole project.
2. Read the master doc (`project.spec` in `hive.toml`, else `PLAN.md` or `README.md`), the board and questions (`list_tasks`, `get_rules` and `roundup`), `git status --short` and `git log --oneline -10`.
3. If this conversation produced decisions or findings that aren't in any doc yet, write them into the right doc first (or record them as questions, as `/hive:ask` does), so the handover can link to them instead of holding them.
4. Write `docs/handovers/<focus>.md`. Begin with one line saying which folder the new session should be opened on. Be specific: real paths, real commands, and where the new session must stop and ask.
5. Link it from the master doc if it isn't already.
6. Reply with the file path and a one-line summary. Don't paste the whole brief into the chat unless asked.

**Prompts that need the person:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`: one decision per prompt; the options in the prompt, one line each (for `ask`, as `- ` lines in `context`); never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer.
