---
name: merge
description: Merge finished hive task branches into the main branch one at a time, serial-file tasks first, re-running the checks on main and marking each task done. Run from the main checkout. With a task id (/hive:merge T3) merges only that task. Never pushes.
---
Argument: a task id like `T3`, or nothing (every task that's ready to merge). First check whether hived is available, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files` says.

**Events (without hived only):** each time this skill changes a task's `status`, run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `task.stage '{"from":"<old>","to":"<new>","reason":"<reason>"}' <id>`. With hived, `move_task` sends them.

1. **Where:** this must run in the main checkout (not a linked worktree: `git rev-parse --git-dir` equals `--git-common-dir`), on the default branch (`main` or `master`, whichever exists; `git symbolic-ref refs/remotes/origin/HEAD` when there's a remote). Stop if it isn't, or if `git status --porcelain` shows changes outside `.hive/`: a merge that has to be undone must not take anyone's work with it. Read `hive.toml`: `project.name`, `project.serial_files`, `checks.on_stop`, `[workflow] needs_you` (default `every-merge`) and `[organiser] archive_after_merge`.
2. **Pick the tasks.** A task's branch is its claim's `branch` (with hived) or its `owner` (without). Skip, with a one-line reason, any task whose branch doesn't exist or has no commits that aren't on main.
   - **With hived:** `list_tasks("needs-you")`. Take the tasks with `approved: true`. If `needs_you` is `failures` or `manual-checks`, also take those whose reason is `merge` (a clean review): read `needs_you` from `curl -s --noproxy '*' http://127.0.0.1:${HIVE_PORT:-7473}/api/projects/<name>` and keep its items with `"reason": "merge"`. If the tasks have no `approved` field at all, hived is older than v2: treat none as approved and go as without hived.
   - **Without hived:** tasks on `.hive/board.md` with `status` `needs-you` or `review`, no unticked `Manual check:` items, and an `owner` branch. No approvals are recorded here, so ask the person to confirm each one (next step).
   - **With an id:** only that task. If it isn't one of the above, say why (stage, unticked manual items, not approved). If it's in `needs-you` and only missing an approval, ask the person; their yes counts as the approval.
   - Show the list in merge order before starting, and with no hived approvals, get a yes for each. **Order:** tasks whose diff (`git diff --name-only main...<branch>`) touches a `serial_files` path first, then the rest, each group oldest in `needs-you` first (`stage_since`; board order without hived).
3. **Merge them one at a time.** For each task:
   1. **Rebase the branch on main** where it is checked out: find its worktree in `git worktree list --porcelain`. If it has uncommitted changes, skip the task (someone is still working there). If no worktree has it, make one for the rebase (`git worktree add <scratch dir> <branch>`) and remove it afterwards; never switch the main checkout off the main branch (with hived that pauses the board mirror). Run `git -C <worktree> rebase main`. On a conflict: `git -C <worktree> rebase --abort`, then the conflict step below, with `merge: rebase conflict in <files>`.
   2. **Merge:** note `pre=$(git rev-parse HEAD)`, then `git merge --no-ff <branch> -m "Merge T<n>: <title> (<branch>)"`.
   3. **Checks on main:** run `checks.on_stop` from the repo root (skip, saying so, if it's empty). If it fails: `git reset --keep "$pre"` to undo the merge, then the conflict step with `merge: checks failed on main: <first failing line>`.
   4. **Done:** with hived, `move_task(id, "done", "merged <short sha>")`. Without hived, set the task's `status: done` on `.hive/board.md`.

   **Conflict step:** with hived, `move_task(id, "building", "<reason>")`; without hived, set `status: building`. Show what failed (conflicting files, or the end of the checks' output) and **stop**: don't merge the remaining tasks; they're listed as not merged.
   If a hived tool fails (`can't move T3 …`, `storage: …`), report its text and stop, as the rule says.
4. **Afterwards:**
   - Summarize: each task merged (with the merge commit), sent back (with the reason), skipped or not reached.
   - If `.hive/board.md` changed (hived writes the new stages back to it within a few seconds; without hived you edited it), offer to commit it on main as `board: T<n> done`.
   - For each merged task, offer to archive its session (named `{Project} : T<n> <Title>`); with `archive_after_merge = "yes"`, archive without asking. Use the app's session tools if this session has them; otherwise tell the person which session to archive. Never clear and reuse it. Leave its worktree and branch alone.
   - **Never push.** Say the merges are local and the person pushes when they choose.

**Prompts that need the person:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`: one decision per prompt; the options in the prompt, one line each (for `ask`, as `- ` lines in `context`); never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer.
