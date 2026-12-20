# Organiser: one session runs the others (draft)

[← plan](../../PLAN.md)

**Status:** draft, from kiln's first run of parallel child sessions. Not built yet; planned as v0.6 in the [roadmap](../roadmap.md).

**Why:** with several worktree sessions, each one edits its own copy of `.hive/board.md`, asks you for manual checks in its own window, and nobody owns the merge order ([the known problem in v0](../architecture.md#the-known-problem-in-v0)). The organiser is one session that owns all of that, so children only build.

```
          you ◄── one queue: manual checks, questions, merges
           │
    organiser session (main checkout, `/hive:organise`)
      owns .hive/board.md · starts children · merges in order
      │ /hive:handover T3      ▲ report: done-when, manual steps, friction
      ▼                        │
    child session (own worktree, branch t3-…) ── /hive:build T3, gated
```

## The role
| Owns | How |
|---|---|
| **The board** | Only the organiser edits `.hive/board.md`, on the main branch. Children never edit their copy; they report, and the organiser applies the change (stage, owner, ticks) |
| **Starting children** | For each ready task whose `files` don't overlap anything in progress: run `/hive:handover T<n>`, start a session in a new worktree with that brief, set the task to `building` with the branch as owner. At most `organiser.max_children` at once (start with 2–3; see Q2 in the top-level questions) |
| **Reports** | Each child ends with a report in a fixed form (below). The organiser checks it against the branch (gate result, diff inside `files`) before moving the task |
| **The needs-you queue** | Manual checks, questions and merges from every child go to `needs-you` on the one board and reach you as one list, ordered by what unblocks the most. You answer in the organiser session; the [panel](panel-mod.md) shows the same list |
| **Small serial tasks** | The organiser may build a small serial task itself on main (for example one that only adds dependencies to a lock file, like hive's H0) instead of starting a child for it |
| **Merge order** | Tasks touching `serial_files` merge first. Then one branch at a time: the child (or organiser) rebases it on main, it merges, the gate re-runs on main, the task goes `done`, the next one rebases. A conflict or a red gate goes back to the child |
| **Friction** | Anything a child reports about hive itself becomes an `about: hive` question |

## The child's side
- **Brief** (`/hive:handover T<n>`), standing alone: the folder and branch to open, the task id, the board's `## Rules`, the spec link, the `files` limits, and what to report back. The child reads its task from the brief, not from its board copy.
- **Builds** with `/hive:build T<n>`. In a linked worktree, `build` reports stage changes instead of editing the board.
- **Report** at the end: task id, branch and head commit; each done-when item with how it was met; gate result; manual-check steps written for a person; anything left open; friction with hive.

## Session lifecycle
- **Names:** every session is named `{Project} : {CurrentTask}`, spaces around the colon: `Hive : H1 Storage`, `Kiln : T3 Hotkeys`. A role session uses its role as the task: `Hive : Organiser`, `Kiln : Organiser`. When a session's task changes, rename it to match.
- **Role sessions** (one organiser per project) are long-lived and kept. Agent levels (Lead, Senior, Junior) are a different thing: they're for [agents](agents.md), not sessions.
- **Child sessions** are one task each: a fresh context in its own worktree and branch, started from the task's brief.
- **After the merge** the organiser archives the child session. It never clears and reuses it: the worktree and branch belong to that task, and a fresh context per task is the point.

## Gates across sessions
The [gate](hooks.md) already judges only its own session's work: each worktree has its own git dir (so the `hive-agents-running` marker and `.git/hive-hooks/` are per worktree), the retry counter is per session, and `git status` sees only that worktree's files. The organiser's own gate runs on main, so it re-checks every merge. To confirm in the first real run: no child's gate ever reports another child's files.

## Command: `/hive:organise`
| Form | Does |
|---|---|
| `/hive:organise` | Show the board, ready tasks, running children and the needs-you queue; offer to start children for ready tasks |
| `/hive:organise start T3 T5` | Write the briefs and start those children |
| `/hive:organise report` | Apply the children's reports to the board, queue their manual checks |
| `/hive:organise merge` | Merge the next branch in order, re-running the gate on main |

## With hived (v1)
[hived](hived.md) takes over the board: children claim and move tasks through its MCP tools (`claim_task`, `move_task`), so there are no copies to reconcile, and `board.md` becomes an export. The needs-you queue is hived's (on the [dashboard](dashboard.md) and panel). The organiser keeps starting children, writing briefs and owning merge order, until `/hive:merge` (v2) automates that last part.

## Changes this needs elsewhere
- [handover](handover.md): a "child brief" form with the report section above.
- `/hive:build`: don't edit the board in a linked worktree; report instead.
- [config](../config.md): `organiser.max_children`.
- [board format](../board-format.md): nothing new; owners stay branch names.
