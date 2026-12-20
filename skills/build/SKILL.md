---
name: build
description: Build one task from the hive board with the implementer agent, gated by the project's checks. With a task id (/hive:build T3) builds that task; with none, claims the next ready one when hived is running.
---
Argument: a task id like `T3`, or nothing. First check whether hived is available, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files` says; it decides how steps 1, 3 and 5 go.

**Events (without hived only):** each time this skill changes a task's `status`, run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `task.stage '{"from":"<old>","to":"<new>"}' <id>`; when it moves to `needs-you`, also `needs-you '{"reason":"manual-check"}' <id>`. See `${CLAUDE_PLUGIN_ROOT}/docs/events.md`. With hived, the tools send these.

1. **Pick the task.**
   - With hived and no id: call `next_ready`. If it's empty, say nothing is ready (from `list_tasks`: what's in progress and what the planned tasks wait on) and stop. Otherwise take the first.
   - With hived and an id: take that id. Don't check readiness yourself; the claim does.
   - Without hived: an id is needed; if there's none, list the ready tasks from `.hive/board.md` and ask which. Read `.hive/board.md`. Stop if the task doesn't exist, isn't `planned`, or has a dependency that isn't `done`.
2. **Branch:** if this session is already on a task branch (a session started in its own worktree is), use it. If it's on the main branch:
   - **With hived, never switch the main checkout to a task branch:** it holds the board mirror, which hived pauses while the checkout is off the main branch. Stop and say the task needs its own worktree: in the desktop app, a new session with its own worktree from the main branch; elsewhere `git worktree add ../<repo>-t<n> -b t<n>-<short-slug>`, then `/hive:build T<n>` from there.
   - **Without hived:** the branch is `t<n>-<short-slug>` (for example `t3-procmon-sampler`); stop now if there are uncommitted changes.
3. **Claim.**
   - With hived: `claim_task(id, agent: "implementer", level, branch)`, where `level` is `[agents] implementer` in `hive.toml` if set, else `senior`. If it fails (`already claimed`, `not ready`, `touches the same files as …`, `no task …`), report the error's text and stop: don't pick another task or edit the board. With hived the session is always on its task branch already (step 2).
   - Without hived: create the branch if needed (`git switch -c`), then set the task's `status: building` and `owner:` to the branch.
4. Run the `implementer` agent on the task. Its own stop is gated (lint + tests). While it runs, pause this session's gate so it doesn't judge half-written files: `touch "$(git rev-parse --absolute-git-dir)/hive-agents-running"` before starting it, and `rm -f` the same path once it has reported back (or failed, or the user stopped it). Don't edit files while waiting for it.
5. **When it finishes with the gate passing:**
   - **With hived, tick** each `done-when` item the implementer reports as met: `tick(id, item)`, where `item` is the item's 1-based position in the task's `done_when` from `list_tasks`. (Without hived, only confirmed manual items are ticked, below.)
   - If any `Manual check:` items are unticked, the task goes to `needs-you`: list each with the implementer's instructions and ask the user to check them. Tick each one they confirm (with hived, `tick(id, item)`; without, in `.hive/board.md`); when all are ticked, the task goes to `review`.
   - Otherwise it goes to `review`.
   - With hived, make each move with `move_task`: first `move_task(id, "verifying", "gate passed")`, then `move_task(id, "needs-you", "manual-check: <n> items")` or `move_task(id, "review")`; after the user ticks every manual item, `move_task(id, "review", "manual checks ticked")`. Without hived, set `status:` on the board.

   Show the `done-when` report and suggest `/hive:review` next.

   If the implementer stops without the gate passing, or the user stops it, say what's left and ask whether to keep the claim. With hived: if retries are used up, `move_task(id, "verifying")` then `move_task(id, "needs-you", "gate-exhausted")`; if the user gives the task up, `release_task(id)`.
