---
name: status
description: Summarize the hive board: ready, in progress, blocked, needs you, and what can run in parallel now.
---
Read `.hive/board.md` and report:
- **Needs you:** tasks in `needs-you`, with the unticked `Manual check:` items or the reason.
- **Ready now** (status `planned`, dependencies done), grouped into sets that can run in parallel: tasks whose `files` globs don't overlap. Tasks ordered by `depends` never compete, so don't compare those.
- In progress and in review, with owners.
- Blocked, and on what.
- The board's `## Rules`, in one line each.
Remind the user that in v0 each worktree's board may be out of date until branches are merged.
