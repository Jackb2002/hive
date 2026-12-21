---
name: merge
description: Merge finished hive task branches into the main branch one at a time, serial-file tasks first, re-running the checks on main and marking each task done. Run from the main checkout. With a task id (/hive:merge T3) merges only that task. Never pushes.
---
Argument: a task id like `T3`, or nothing (every task that's ready to merge). First check hive's tools, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hive-needs-hived` says; without them, say `hive needs hived` in one line and stop. `move_task` sends the stage events.

1. **Where:** this must run in the main checkout (not a linked worktree: `git rev-parse --git-dir` equals `--git-common-dir`), on the default branch (`main` or `master`, whichever exists; `git symbolic-ref refs/remotes/origin/HEAD` when there's a remote). Stop if it isn't, or if `git status --porcelain` shows changes outside `.hive/`: a merge that has to be undone must not take anyone's work with it. Read `hive.toml`: `project.name`, `project.serial_files`, `checks.on_stop`, `[workflow] needs_you` (default `every-merge`) and `[organiser] archive_after_merge`.
2. **Pick the tasks.** A task's branch is its claim's `branch`. Skip, with a one-line reason, any task whose branch doesn't exist or has no commits that aren't on main.
   - `list_tasks("needs-you")`. Take the tasks with `approved: true`. If `needs_you` is `failures` or `manual-checks`, also take those whose reason is `merge` (a clean review): read `needs_you` from `curl -s --noproxy '*' http://127.0.0.1:${HIVE_PORT:-7473}/api/projects/<name>` and keep its items with `"reason": "merge"`. If the tasks have no `approved` field at all, hived is older than v2: take the `needs-you` and `review` tasks with no unticked `Manual check:` items and a claim branch, treat none as approved, and ask the person to confirm each one (next step).
   - **With an id:** only that task. If it isn't one of the above, say why (stage, unticked manual items, not approved). If it's in `needs-you` and only missing an approval, ask the person; their yes counts as the approval.
   - Show the list in merge order before starting, and with no approvals recorded, get a yes for each. **Order:** tasks whose diff (`git diff --name-only main...<branch>`) touches a `serial_files` path first, then the rest, each group oldest in `needs-you` first (`stage_since`).
3. **Merge them one at a time.** For each task:
   1. **Rebase the branch on main** where it is checked out: find its worktree in `git worktree list --porcelain`. If it has uncommitted changes, skip the task (someone is still working there). If no worktree has it, make one for the rebase (`git worktree add <scratch dir> <branch>`) and remove it afterwards; never switch the main checkout off the main branch. Run `git -C <worktree> rebase main`. On a conflict: `git -C <worktree> rebase --abort`, then the conflict step below, with `merge: rebase conflict in <files>`.
   2. **Merge:** note `pre=$(git rev-parse HEAD)`, then `git merge --no-ff <branch> -m "Merge T<n>: <title> (<branch>)"`.
   3. **Checks on main:** run `checks.on_stop` from the repo root (skip, saying so, if it's empty). If it fails: `git reset --keep "$pre"` to undo the merge, then the conflict step with `merge: checks failed on main: <first failing line>`.
   4. **Done:** `move_task(id, "done", "merged <short sha>")`.

   **Conflict step:** `move_task(id, "building", "<reason>")`. Show what failed (conflicting files, or the end of the checks' output) and **stop**: don't merge the remaining tasks; they're listed as not merged.
   If a hived tool fails (`can't move T3 …`, `storage: …`), report its text and stop, as the rule says.
4. **Afterwards:**
   - Summarize: each task merged (with the merge commit), sent back (with the reason), skipped or not reached.
   - For each merged task, offer to archive its session (named `{Project} : T<n> <Title>`); with `archive_after_merge = "yes"`, archive without asking. Use the app's session tools if this session has them; otherwise tell the person which session to archive. Never clear and reuse it. Leave its worktree and branch alone.
   - **Never push.** Say the merges are local and the person pushes when they choose.

**Prompts that need the person:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`: one decision per prompt; the options in the prompt, one line each (for `ask`, as `- ` lines in `context`); never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer.
