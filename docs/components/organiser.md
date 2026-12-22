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
    hived (the board: tasks and rules)
```

## The role
| Owns | How |
|---|---|
| **Its place** | The project's main checkout, on the default branch, always. It never switches branches there: children branch from it and merges land on it (kiln's T3 once ran in the main checkout) |
| **Starting children** | One child session per task, each in its own new worktree and branch, started from its brief. At most `[organiser] max_children` at once (2 if unset). No two children whose `files` could meet, unless [`overlap = "rebase"`](#overlapping-tasks); under either setting a task touching `serial_files` runs with no other serial-file child, and starts first |
| **The board** | It lives in hived ([hive needs hived](skills.md#hive-needs-hived)). Children claim, move and tick through the tools themselves; the organiser reads (`list_tasks`, `get_rules`, `roundup`), approves plans with `move_task`, and adds new tasks found in reports with `add_task` on your yes. There's no board file to commit |
| **Reports** | Each child ends with a [report](handover.md#report). The organiser checks it against the branch (head commit, diff inside `files`) before applying it, and compares it with hived's state |
| **The needs-you queue** | One list across every child: manual checks with the child's steps, merges, answers, failed gates, ordered by how many tasks each unblocks. The same list is on the [dashboard](dashboard.md) and panel; you answer in either place or in the organiser session |
| **Merge order** | `/hive:merge`: serial-file tasks first, then one branch at a time (rebase, renumber migrations, merge, gate on the default branch, `done`). A conflict or a red gate goes back to `building`, and the child is told |
| **Housekeeping** | After a merge, archives the child's session (and so its worktree) by itself; with `archive_after_merge = "no"` it asks first. Never clears or reuses one: a fresh context per task is the point |
| **Friction** | Anything a child reports about hive itself becomes an `about: hive` question |
| **Calls for you** | Only with [`conveyor = "on"`](#conveyor-mode): low-risk tasks run through without asking, each call recorded with its reason |

## Command: `/hive:organise`
| Form | Does |
|---|---|
| `/hive:organise` | The needs-you queue, the children (stage, branch, session state), what's ready and how many slots are free; offers to start the ready set |
| `/hive:organise start T3 T5` | Checks each against the limits above, writes each brief with `/hive:handover T<n>`, starts each child (no ids: the ready set) |
| `/hive:organise report` | Applies children's reports: checks each against its branch, compares it with hived's state, queues manual checks, turns friction into questions |
| `/hive:organise merge [T<n>]` | Runs `/hive:merge`, archives the merged children (asks first under `archive_after_merge = "no"`), shows what became ready |

A child counts from when its brief is written (`.hive/briefs/T<n>.md`), not from its claim, so two starts in a row can't overrun `max_children` or overlap before the first child has claimed.

## Overlapping tasks
By default two tasks whose `files` could meet never run at once: one writer per file. `[organiser] overlap = "rebase"` in [`hive.toml`](../config.md) trades that for more tasks at once and a rebase at merge. Anything else, and a file that can't be read, means `"refuse"`. hived reads the main checkout's file at each call, never a task worktree's copy.

| | `"refuse"` (default) | `"rebase"` |
|---|---|---|
| `claim_task`, the dashboard's start, `edit_task` on a task at work | Refused when `files` meet a task in building, verifying or review | Allowed |
| `next_ready` and `ready` | Leave such a task out | Include it |
| What's said | The error names the tasks | `overlaps: [{task, files}]` on the task in the answers of `claim_task`, `next_ready`, `list_tasks` and the project route, and on its dashboard card |
| `/hive:organise` | Starts no two children that could meet | Starts them up to `max_children` and says which overlap |

**Serial files run alone under either setting.** Two tasks that can both change any `project.serial_files` entry never run at once, even when each would change a different one (one a manifest, the other its lock file). A task holds them while it's in building, verifying or review, **and while it waits in `needs-you` or `blocked` with its claim**: the next one can't start until it's done or released, so a merge send-back can always go back to `building` without meeting another. So a serial task waiting on you holds the others up. `depends` doesn't excuse this for two claimed tasks. The refusal names the task holding the files, says when it is only waiting, and names the serial files.

Editing a task at work is refused only for what the edit adds or widens, so a task can be narrowed after the setting or `serial_files` changes. On Windows and macOS, `files` and `serial_files` are compared ignoring case, as their file systems do.

**At merge**, whatever the setting, `/hive:merge` takes one branch at a time:
1. Rebases it on the new default branch in its own worktree (a worktree with uncommitted work is skipped). A conflict sends the task back to `building` with `rebase onto main and fix: <files>`, and the organiser messages its child.
2. If a migration the branch adds (`<number>_<name>` in a `migrations` folder) has a number the default branch already uses, renumbers the branch's new ones to the next free numbers with [`renumber-migrations.sh`](../../skills/merge/renumber-migrations.sh), commits, and reruns the checks on the branch; a failure sends the task back. The script fixes references by name in the files the branch changed, and lists for the session to check the added lines that mention an old number (with or without its leading zeros) and any name it couldn't safely rewrite (the same one in two folders that renumber differently, say). It undoes its own changes if a step fails. It doesn't see other layouts (a folder per migration), version counts in files the branch didn't change, or a count the branch and the default branch both changed the same way (two branches each bumping it to 9): after any renumbering, search for that count.

A branch that had no worktree is rebased in a temporary one, where dependencies may not be installed: the rerun on the branch is skipped there, and the checks after the merge stand in for it.
3. Merges, and runs the checks on the default branch.

A child sent back rebases its own branch, resolves, renumbers if need be, runs the checks and reviews again (`/hive:build`, "Sent back").

## Conveyor mode
By default the organiser asks before it starts or merges anything you didn't ask for. With `[organiser] conveyor = "on"` in [`hive.toml`](../config.md) it runs low-risk tasks through by itself: start, merge, checks on the default branch, roll out, archive, next. Off is the default, and with it off nothing on this page changes. hived reads the main checkout's file, never a task worktree's copy.

### Risk decides what runs unasked
Each task has a risk level, `low` or `high`. **A task with no level counts as high**, and so does anything in doubt.

| | Low | High, or no level |
|---|---|---|
| Start | By itself, when it's ready and a slot is free | Asks you once |
| A child's question, a manual check, a decision | The organiser first, you if it can't settle it | You; the organiser adds what it found |
| Merge | By itself, unless `[workflow] needs_you` is `every-merge` (the default) | You approve it |

- **Set by** the planner when it adds the task ([how it rates](../../agents/planner.md)), and by you on the dashboard: Edit task, Risk. Tasks from before conveyor have none, so none of them runs through until you give it one.
- **Only you can lower it.** A session can raise a task to `high` but not lower or clear it, and a child can't change its own task's risk or add a low-risk task.
- **Changing a task's files or spec keeps its level**, so the organiser reads the task and its diff against the list below again before it starts and before it merges.
- **On the dashboard** a card says `low risk` or `high risk`; while conveyor is on, a task with neither says `no risk level`.

**Always high, whatever the task's level says**: when one of these turns up, in the spec, a question or the branch's diff, the organiser raises the task to `high` and brings it to you:
1. Data could be lost: deleting, overwriting or migrating data someone keeps.
2. Anything outward-facing: pushing anything but the default branch, changing a repo or its visibility, publishing, messages to other people.
3. Security, permissions, or hive's own gate, pause and conveyor rules.
4. Spending money or API credit.
5. A failing gate or check the organiser can't fix: the same task sent back twice, or a check that fails on the default branch without the merge.
6. A spec that is unclear or contradicts itself.

Settings that ask still ask: `needs_you = "every-merge"` keeps every merge yours, `approve_plans = "yes"` every plan, `archive_after_merge = "no"` the archiving.

### Answer first
Every needs-you item on a low-risk task goes to the organiser before you, and so does a question on no task, unless a child asked it whose task isn't low risk, or that has claimed none. The dashboard lists these under **With the organiser first**; you can still answer any of them there. The organiser:
- **answers a question** when the spec, the docs or an earlier decision holds the answer, and names where;
- **does a manual check** its own tools can really verify (the browser pane, hived's routes, running the built program on scratch data), and ticks it as "checked by organiser";
- **settles a decision** that has one clear answer in the spec or in what you decided before;
- **passes on the rest**, and then it's under Needs you like any other, and hived refuses the organiser's calls on it: a check that needs your eyes, ears, hands or accounts, a matter of taste, or anything on the list above.

### Every call is recorded
The organiser makes each call with the [`decide` tool](../hived-contract.md#conveyor-risk-and-decisions), which does it and records it with the reason in one step (`organiser.decided`). A child's tick on a manual check doesn't count as somebody having looked, even when you told the child so in its chat, because hived can't tell the two apart: it refuses the organiser's merge until you tick the item on the dashboard, or the organiser checks it. The dashboard lists the calls under **Decided by organiser**, each with **Send back**. Sending one back makes the task high risk, reopens the question or unticks the check, and tells the organiser. It can't unmerge: for a merged task the organiser asks you whether to revert.

**What hived can't check.** hived refuses `decide` from a task worktree and from a session that holds a claim, so a child can't make a call in the organiser's name by using its tools as they are. It can't prove that a session in the main checkout is the organiser: any session there without a claim passes. Events posted from outside are marked and never shown as decisions. And `answer`, `tick` and `move_task` still work for every session, as they did before, so recording relies on the organiser following its skill.

### When it stops
It asks for the high-risk list, a high-risk start or merge, a check that needs you, and a refused claim, and goes on with everything those don't hold up. **Pause** stops it starting and merging: hived refuses both, and it goes on answering. It works in turns: when a child reports, when you act on the dashboard or write to it. A change that sends it nothing, such as a new risk level or turning conveyor on, is picked up at its next turn; `/hive:organise` gives it one.

**The desktop app may refuse to start a session** on a turn that an event began rather than you. Then the organiser leaves a session card to click and says so in one line; the task keeps its slot. In a terminal it can't start sessions at all, so it prints the command for each.

### After a merge
- **Push:** never, unless `[organiser] push_after_merge = "yes"`. Then it pushes the default branch to its own upstream, plainly, once the checks have passed. A refused push comes to you; it never forces.
- **Rolling out hived** applies only to hive's own repo, after a merge that changed `hived/`: [Updating hived](../install.md#updating-hived), where `hived upgrade` tries the migrations on a copy of the database first. If it refuses, the organiser stops merging and tells you.

## In the app, or in a terminal
- **Claude desktop app:** when the organiser session has the app's session tools, it starts each child with `start_session` (fresh context, `cwd` set to the project root so the worktree is cut from the project's own repo even when the organiser runs elsewhere, its own worktree from the default branch, branch `t<n>-<slug>` plus the app's prefix and suffix, titled with the child's name, the brief as its prompt), finds children with `list_sessions` by title, renames itself `{Project} : Organiser`, and archives merged children with `archive_session`. A child's report reaches the organiser by itself when the child ends its turn.
- **Anywhere else:** the organiser prints the commands (`git worktree add … -b t<n>-<slug> <default>`, then `claude -n "<name>" "$(cat .hive/briefs/T<n>.md)"` in that folder) and, after a merge, the `git worktree remove` and `git branch -d` to run. You paste each child's report into `/hive:organise report`.

## Sessions
- **Names:** `{Project} : {CurrentTask}`, spaces around the colon: `Kiln : T3 Hotkeys`, `Hive : Organiser`. `{Project}` is `project.name` with a capital first letter.
- **Role sessions** (one organiser per project) are long-lived and kept. Agent levels (Lead, Senior, Junior) are a different thing: they're for [agents](agents.md), not sessions.
- **Child sessions** are one task each: a fresh context in its own worktree and branch, started from the task's brief, archived after the merge.
- Children don't message other sessions with findings (kiln's Q5: that failed across projects); findings go in the report or as questions.

## The child's side
- **Brief** ([form](handover.md#child-brief)): the folder and branch, the task in full, the board's rules (`get_rules`), `serial_files` and checks, how to work, when to stop, and the report form.
- **Builds** with `/hive:build T<n>` (which claims) and `/hive:review`. State goes through the tools (manual items too, with `tick`, which kiln's Q9 found missing).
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
- The organiser was walked against the [contract](../hived-contract.md#mcp-tools), not run against a live hived. The T24 board tools (`add_task` for left-open items, `get_rules` for briefs) likewise.
