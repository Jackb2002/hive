---
name: build
description: Build one task from the hive board (e.g. /hive:build T3) with the implementer agent, gated by the project's checks.
---
Argument: a task id like `T3`. (v0 needs the id; v1 will claim the next ready task.)

**Events:** each time this skill changes a task's `status`, run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `task.stage '{"from":"<old>","to":"<new>"}' <id>`; when it moves to `needs-you`, also `needs-you '{"reason":"manual-check"}' <id>`. See `${CLAUDE_PLUGIN_ROOT}/docs/events.md`.

1. Read `.hive/board.md`. Stop if the task doesn't exist, isn't `planned`, or has a dependency that isn't `done`.
2. **Branch:** if this session is on the main branch, create and switch to `t<n>-<short-slug>` (for example `t3-procmon-sampler`) with `git switch -c`; stop if there are uncommitted changes. If already on another branch, use it. (In the desktop app, a session started in its own worktree is already on its own branch.)
3. Set the task's `status: building` and `owner:` to the branch.
4. Run the `implementer` agent on the task. Its own stop is gated (lint + tests). While it runs, pause this session's gate so it doesn't judge half-written files: `touch "$(git rev-parse --absolute-git-dir)/hive-agents-running"` before starting it, and `rm -f` the same path once it has reported back (or failed, or the user stopped it). Don't edit files while waiting for it.
5. When it finishes with the gate passing:
   - If any `Manual check:` items are unticked, set `status: needs-you`, list each with the implementer's instructions, and ask the user to check them. Tick the ones they confirm; when all are ticked, set `status: review`.
   - Otherwise set `status: review`.
   Show the `done-when` report and suggest `/hive:review` next.
