# Organiser: one session runs the others

[← plan](../../PLAN.md)

**Status:** built in v2 (the v0.6 milestone) as `/hive:organise` ([skill](../../skills/organise/SKILL.md)), with the child brief in [`/hive:handover T<n>`](handover.md#child-brief) and merging in `/hive:merge`. Designed from a day of doing the role by hand for kiln and hive.

**Why:** with several worktree sessions, each one would edit its own copy of the board, ask you for manual checks in its own window, and nobody would own the merge order ([the known problem in v0](../architecture.md#the-known-problem-in-v0)). The organiser is one session that owns all of that, so children only build.

```
          you ◄── one queue: manual checks, questions, merges
           │
    organiser session (main checkout, default branch, `/hive:organise`)
      starts children · applies reports · merges in order · archives
      │ brief (.hive/briefs/T3.md)      ▲ report: done-when, gate, manual steps, friction
      ▼                                 │
    child session (own worktree and branch) ── /hive:build T3, /hive:review, gated
      │ claim_task / move_task / tick / ask
      ▼
    hived (the board; .hive/board.md in the main checkout is its mirror)
```

## The role
| Owns | How |
|---|---|
| **Its place** | The project's main checkout, on the default branch, always. It never switches branches there: children branch from it, and hived pauses the board mirror while it's off the default branch (kiln's T3 once ran in the main checkout) |
| **Starting children** | One child session per task, each in its own new worktree and branch, started from its brief. At most `[organiser] max_children` at once (2 if unset). No two children whose `files` could meet; a task touching `serial_files` runs with no other serial-file child, and starts first |
| **The board** | With hived, children claim, move and tick through the tools themselves and the organiser only reads (`list_tasks`, `roundup`) and commits the main checkout's mirror. Without hived, only the organiser edits `.hive/board.md`, on the default branch, from children's reports |
| **Reports** | Each child ends with a [report](handover.md#report). The organiser checks it against the branch (head commit, diff inside `files`) before applying it, and compares it with hived's state |
| **The needs-you queue** | One list across every child: manual checks with the child's steps, merges, answers, failed gates, ordered by how many tasks each unblocks. The same list is on the [dashboard](dashboard.md) and panel; you answer in either place or in the organiser session |
| **Merge order** | `/hive:merge`: serial-file tasks first, then one branch at a time (rebase, merge, gate on the default branch, `done`). A conflict or a red gate goes back to `building` |
| **Housekeeping** | After a merge, archives the child's session (and so its worktree) by itself; with `archive_after_merge = "no"` it asks first. Never clears or reuses one: a fresh context per task is the point |
| **Friction** | Anything a child reports about hive itself becomes an `about: hive` question |

## Command: `/hive:organise`
| Form | Does |
|---|---|
| `/hive:organise` | The needs-you queue, the children (stage, branch, session state), what's ready and how many slots are free; offers to start the ready set |
| `/hive:organise start T3 T5` | Checks each against the limits above, writes each brief with `/hive:handover T<n>`, starts each child (no ids: the ready set) |
| `/hive:organise report` | Applies children's reports: checks each against its branch, updates the board (files only), queues manual checks, turns friction into questions |
| `/hive:organise merge [T<n>]` | Runs `/hive:merge`, commits the board, archives the merged children (asks first under `archive_after_merge = "no"`), shows what became ready |

A child counts from when its brief is written (`.hive/briefs/T<n>.md`), not from its claim, so two starts in a row can't overrun `max_children` or overlap before the first child has claimed.

## In the app, or in a terminal
- **Claude desktop app:** when the organiser session has the app's session tools, it starts each child with `start_session` (fresh context, `cwd` set to the project root so the worktree is cut from the project's own repo even when the organiser runs elsewhere, its own worktree from the default branch, branch `t<n>-<slug>` plus the app's prefix and suffix, titled with the child's name, the brief as its prompt), finds children with `list_sessions` by title, renames itself `{Project} : Organiser`, and archives merged children with `archive_session`. A child's report reaches the organiser by itself when the child ends its turn.
- **Anywhere else:** the organiser prints the commands (`git worktree add … -b t<n>-<slug> <default>`, then `claude -n "<name>" "$(cat .hive/briefs/T<n>.md)"` in that folder) and, after a merge, the `git worktree remove` and `git branch -d` to run. You paste each child's report into `/hive:organise report`.

## Sessions
- **Names:** `{Project} : {CurrentTask}`, spaces around the colon: `Kiln : T3 Hotkeys`, `Hive : Organiser`. `{Project}` is `project.name` with a capital first letter.
- **Role sessions** (one organiser per project) are long-lived and kept. Agent levels (Lead, Senior, Junior) are a different thing: they're for [agents](agents.md), not sessions.
- **Child sessions** are one task each: a fresh context in its own worktree and branch, started from the task's brief, archived after the merge.
- Children don't message other sessions with findings (kiln's Q5: that failed across projects); findings go in the report or, with hived, as questions.

## The child's side
- **Brief** ([form](handover.md#child-brief)): the folder and branch, the task in full, the board's `## Rules`, `serial_files` and checks, how to work, when to stop, and the report form.
- **Builds** with `/hive:build T<n>` (which claims, with hived) and `/hive:review`. It never edits `.hive/board.md`: with hived, state goes through the tools (manual items too, with `tick`, which kiln's Q9 found missing); without hived, it reports.
- **Report** ([form](handover.md#report)) as its last message.

## Gates across sessions
The [gate](hooks.md) judges only its own session's work: each worktree has its own git dir (so the `hive-agents-running` marker and `.git/hive-hooks/` are per worktree), the retry counter is per session, and `git status` sees only that worktree's files. `/hive:merge` re-runs the checks on the default branch after each merge. To confirm in the first real run: no child's gate ever reports another child's files.

## Prompts that need you
Every prompt the person has to answer (an `ask`, a task moved to `needs-you`, a question in a session) follows one rule, so it can be answered on the spot, from the dashboard or panel, without opening anything:
- **One decision per prompt.** Two decisions are two prompts.
- **The options are in the prompt itself, one line each.** Never "read file X to decide": put what the person needs to decide in the prompt.
- **Yes/no or pick-one** wherever possible; free text only when the answer really is open.
- **Say what happens on each answer** ("Yes: merges T4 next. No: back to building with your reason").
- **`ask` callers pass the short options in `context`**: one option per line starting with `- ` (for example `- Yes: merge T4 now`). Any other lines of `context` are the link or note, shown as "More". The dashboard and panel show each `- ` line as a button that answers with that text; the free-text box stays for anything else.
- **Manual checks are numbered steps with what you should see**, written in full on the task and on one line ("1. Run X; you should see Y. 2. Do Z; you should see W."): hived reads each done-when item as one line, so the steps go inline, not on separate lines. The card shows the unticked check text itself, with Yes (ticks it) and a quiet "No, send back". The `needs-you` reason is plain, e.g. "check by hand: <item text>".
- **Each card leads with the one action that answers it:** Approve for a merge, Yes / No for a manual check, the option buttons for a question. Send back is a small secondary link and its note is optional ("what's wrong? (optional)").
- **Approved merges.** After Approve the card reads "Approved, waiting for the organiser to merge" with no other buttons.

## Not verified yet
- The app path end to end: starting, finding and archiving real child sessions wasn't run while kiln was live; it follows the session tools' documented inputs.
- With hived, the organiser was walked against the [contract](../hived-contract.md#mcp-tools), not run against a live hived.
