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
| **A wrong design** | Holds the tasks that rely on it until the design is settled ([when the design is wrong](#when-the-design-is-wrong)) |
| **Calls for you** | Only with [`conveyor = "on"`](#conveyor-mode): it rates each task's risk and runs those your [`autonomy`](#how-much-runs-unasked) setting allows without asking, each call recorded with its reason |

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
By default the organiser asks before it starts or merges anything you didn't ask for. With `[organiser] conveyor = "on"` in [`hive.toml`](../config.md) it runs tasks through by itself: start, merge, checks on the default branch, roll out, archive, next. Off is the default, and with it off nothing on this page changes. hived reads the main checkout's file, never a task worktree's copy.

Two separate things decide what runs unasked:
- **Risk belongs to a task, and hive decides it.** You never have to rate one.
- **Autonomy belongs to a project, and you decide it**, once: how much risk may run without asking you.

### How much runs unasked
`[organiser] autonomy`, also on the dashboard under Settings, Parallel work:

| `autonomy` | Runs unasked | Asks you first |
|---|---|---|
| `careful` (default, and for anything else written there) | Low risk | Medium and high |
| `balanced` | Low and medium | High |
| `hands-off` | Every level | Only what [always asks](#what-always-asks) |

"Runs" means hive starts the task when it's ready and a slot is free, settles its questions, checks and decisions first ([below](#answer-first)), and merges it. hived holds the organiser to the setting: it refuses the calls the setting doesn't allow. No session may change `autonomy` or turn conveyor on. The person can set all of it at once with the [Autonomous preset](../settings.md#autonomous-and-its-safeguards).

Settings that ask still ask, whatever the autonomy: `[workflow] needs_you = "every-merge"` (the default) keeps every merge yours, `approve_plans = "yes"` every plan, `archive_after_merge = "no"` the archiving.

### How hive rates a task
| Level | Means |
|---|---|
| `low` | The checks would catch a mistake, or a revert undoes it: docs, tests, a small change in one place |
| `medium` | A mistake could get past the checks and be a nuisance, but a revert still undoes it: behaviour people use, a change across several parts, a shared interface |
| `high` | A mistake would be hard to undo or would reach far: anything on the always-ask list, or in doubt |

- **Every level has a one-line reason.** The planner rates each task it adds ([how](../../agents/planner.md)); the organiser rates any task that has no level on its next pass. A task without one never runs unasked: it is rated first.
- **A task a building session adds is a proposal**: high risk, and it asks you before anything happens to it (`a session building another task added it`). Set its level to let it run by your setting, or let hive decide. (Not marked: one added while conveyor was off, or by a session still running a hived from before this.)
- **The organiser may lower a level as well as raise it**, when the task or what it learnt about it says so. Each time it's listed under **Decided by organiser** with its reason and **Send back**.
- **The session that builds a task can't rate it**, nor can any other session that is building one.
- **You can set a level** (Edit task, Risk), but never need to. hive may then raise it, never go below it. `Hive decides` hands it back. A level is not a yes to what [always asks](#what-always-asks): such a task still asks.
- **On the dashboard** a card shows the level, with the reason on hover, and the task's drawer shows the reason and who set it. When the setting stops a task, its card says so in one line.
- **Changing a task's files or spec keeps its level**, so the organiser reads the task again before it starts it, and its diff before it merges it.

### What always asks
These ask you under every setting, `hands-off` included:
1. **Possible data loss** (`data-loss`): deleting, overwriting or migrating data someone keeps.
2. **Spending money or API credit** (`money`).
3. **Publishing or reaching outside the repo** (`outside`): pushing anything but the default branch, changing a repo or its visibility, messages to other people.
4. **Security, permissions, or hive's own gate, pause, conveyor and autonomy rules** (`security`).
5. **A failing check the organiser can't fix** (`check`): a gate used up twice, the same task sent back twice, or a check that fails on the default branch without the merge.
6. **A spec too unclear to build** (`spec`), or one that contradicts itself.

When the organiser finds one, in the spec, a question or the diff, it marks the task with that reason. The task is then high risk and shows `always asks`, and hived refuses every call on it until you press **Let hive decide again**; setting a level doesn't lift it. A yes to one start or merge covers just that one.

**Who enforces what.** hived can't read a spec or a diff, so the list is shared:

| hived refuses by itself | The organiser has to notice |
|---|---|
| Anything on a task marked as above, or one with a decision you sent back | Data loss, money, reaching outside, and security in the task's work |
| A task whose `files` could match `hive.toml` or `.claude/settings.json` / `settings.local.json` in the project root (a pattern like `**` does), or with `..` in one | A change to hive's rules anywhere else (hive's own scripts, say), or outside the task's `files` |
| Anything on a task whose gate is used up for the second time | The other failing checks |
| Starting a task with no `files` or no done-when items | A spec that has items but is unclear |
| Removing a task you rated or that always asks (so it can't be added again without the mark), and its builder taking hive's rules out of its `files` | |

### An idea is enough
Add one line: a title in New task on the dashboard, or say it to the organiser. With conveyor on, the dashboard's reaches the organiser by itself, also from Backlog; what you added before hived's upgrade to this doesn't, and is picked up on the organiser's next pass. It works out the spec, files, done-when, role and risk, then runs it if the setting allows. If it can't tell what you want, it asks you one question.

`approve_plans = "yes"` still asks: the idea waits, worked out, for your yes before it can start (in `spec`, or in `planned` without done-when items if that's where you put it). A backlog task that already has done-when items is parked: hive rates it and leaves it there.

### When it asks you
The prompt says what is risky, why this project's setting stops it, and takes a yes or no:

> Start T7 (Rebuild the events table)? It is high risk: it rewrites data people keep. This project's autonomy is `balanced`, so only low and medium risk runs unasked.
> - Yes: start T7 now
> - No: leave T7 planned

It asks once, in chat and under Needs you. For a merge, the task's own card is the prompt: Approve merge or Send back, with the line that says why it asks.

### Answer first
Every needs-you item on a task the setting allows goes to the organiser before you, and so does a question on no task, unless a child asked it whose task the setting doesn't allow, or that has claimed none. The dashboard lists these under **With the organiser first**; you can still answer any of them there. The organiser:
- **answers a question** when the spec, the docs or an earlier decision holds the answer, and names where;
- **does a manual check** its own tools can really verify (the browser pane, hived's routes, running the built program on scratch data), and ticks it as "checked by organiser";
- **settles a decision** that has one clear answer in the spec or in what you decided before;
- **passes on the rest**, and then it's under Needs you like any other, and hived refuses the organiser's calls on it: a check that needs your eyes, ears, hands or accounts, a matter of taste, or anything that [always asks](#what-always-asks).

### Every call is recorded
The organiser makes each call with the [`decide` tool](../hived-contract.md#conveyor-risk-and-decisions), which does it and records it with the reason in one step (`organiser.decided`). A child's tick on a manual check doesn't count as somebody having looked, even when you told the child so in its chat, because hived can't tell the two apart: it refuses the organiser's merge until you tick the item on the dashboard, or the organiser checks it. The dashboard lists the calls under **Decided by organiser**, each with **Send back**. Sending one back, a rating included, reopens the question or unticks the check, and tells the organiser. From then on the task asks you about everything, under every setting, until you set its risk or press **Let hive decide again** (for a task that already always asked, only the second). It can't unmerge: for a merged task the organiser asks you whether to revert.

**What hived can't check.** hived refuses `decide` from a task worktree and from a session that holds a claim, so a child can't make a call in the organiser's name by using its tools as they are. It can't prove that a session in the main checkout is the organiser: any session there without a claim passes. Events posted from outside are marked and never shown as decisions. And `answer`, `tick`, `move_task` and `claim_task` (which looks at no risk level) still work for every session, as they did before, so recording relies on the organiser following its skill. A session can also write to `hive.toml` like any other file: hive's skills and tools never do, but hived can't tell who saved it, so it is git that shows you a change there.

### When it stops
It asks for what [always asks](#what-always-asks), a start or merge above the project's setting, a check that needs you, and a refused claim, and goes on with everything those don't hold up. **Pause** stops it starting and merging: hived refuses both, and it goes on answering. It works in turns: when a child reports, when you act on the dashboard or write to it. A change that sends it nothing, such as a new risk level, a new `autonomy` or turning conveyor on, is picked up at its next turn; `/hive:organise` gives it one.

**The desktop app may refuse to start a session** on a turn that didn't begin with a message from you, over Remote Control too (a message sent while a turn runs doesn't count). If it says not to try again, the organiser makes no other attempt on that turn, a session card included, and says in one line that a new message starts them, or, if that is refused too, you start them in the desktop app. It leaves a card to click only when the refusal allows one, and only when it runs in the project root. The task keeps its slot. In a terminal it can't start sessions at all, so it prints the command for each.

### After a merge
- **Push:** never, unless `[organiser] push_after_merge = "yes"`. Then it pushes the default branch to its own upstream, plainly, once the checks have passed. A refused push comes to you; it never forces.
- **Rolling out hived** applies only to hive's own repo, after a merge that changed `hived/`: [Updating hived](../install.md#updating-hived), where `hived upgrade` tries the migrations on a copy of the database first. If it refuses, the organiser stops merging and tells you.

## When the design is wrong
A building agent sometimes finds that the spec or design can't meet its task, contradicts the code, or could only be met with a workaround. A workaround would be built on by the next task, so hive stops, settles the design and only then carries on. The steps are in the [skill](../../skills/organise/SKILL.md#design-found-wrong); they apply with conveyor on or off.

| Who | Does |
|---|---|
| Building agent | Stops instead of working around it, and reports the evidence, what it affects, the change it suggests and what is built. Its session asks a question starting `Design:` |
| Reviewer | Also asks whether the spec itself is right, and reports a wrong one as `from the spec` |
| Organiser | Checks the evidence, holds what relies on the design, gets a proposal, settles it or asks you, updates tasks and docs, hands the work back |
| Architect (`planner`) | Proposes the changed design. Changes nothing |
| You | Answer one yes or no, when the organiser may not settle it |

**Settled without asking** only when all of these hold; otherwise you're asked:
- conveyor is on, and every affected task that isn't `done` is one your [`autonomy`](#how-much-runs-unasked) allows, the one that found it included;
- nothing in the change is on the [always-ask list](#what-always-asks), a spec that contradicts itself included;
- `approve_plans` isn't `yes`;
- it changes how the thing is built, not what you asked for: no feature, promise or done-when result is taken away;
- this part of the design hasn't been changed for the same problem before;
- the organiser would stand behind the proposal: with two that are equally good, or none, it doesn't.

No setting, permission or always-ask rule is different because of this. A yes covers the change and the task edits it names, never a start or a merge.

**How a hold shows.** A ready task is moved to `blocked` with the reason on its card, so hived lets nobody claim or start it. A running one is told by the organiser and isn't merged, unless you then say to. Once the design is changed, a running one that has to change waits in `blocked` until the task that writes the new docs is merged. The organiser keeps a note, `.hive/briefs/design-T<n>.md` (not committed): its state, the evidence, the affected tasks, and the work done as kept, changed or dropped.

### Walk-through: one dependent ready, one running
An invented project. `docs/design.md#changes` says each change event carries the changed item, and the page redraws from it. The code sends only the item's id. Conveyor is on, `autonomy = "balanced"`, `approve_plans` is `no`, `max_children` is 3, and all four tasks are low or medium:

| Task | Is | Stage at the start |
|---|---|---|
| T5 | Show changes live. Done-when: a change shows with no further request | `building` |
| T6 | A count badge fed by the events. Relies on the design | `building` |
| T7 | An activity list built from the events. Relies on it; ready | `planned` |
| T8 | A dark theme. Doesn't rely on it; ready | `planned` |

The proposal: events carry the item. It changes how it's built and keeps every done-when result, so the organiser may settle it.

| # | Who | Call | T5 | T6 | T7 | T8 |
|---|---|---|---|---|---|---|
| 1 | T5's agent | Stops and returns the evidence | building | building | planned | planned |
| 2 | T5's session | Commits, `ask("Design: T5 can't be built as …", T5)`: Q12 | needs-you | building | planned | planned |
| 3 | Organiser | Reads the spec and T5's code, writes `design-T5.md` | needs-you | building | planned | planned |
| 4 | Organiser | `move_task(T7, "blocked", "design in question: see design-T5.md")` | needs-you | building | blocked | planned |
| 5 | Organiser | `SendMessage` to T6: stop what rests on it, carry on with the rest. Says `holding T7; told T6`. T8 starts as usual | needs-you | building | blocked | planned |
| 6 | `planner` | Returns the proposal; the organiser adds it to the note | needs-you | building | blocked | planned |
| 7 | Organiser | `decide("settle", …)` for T6 and T7, then `decide("answer", …, Q12)` | needs-you | building | blocked | planned |
| 8 | Organiser | Lists work done as kept, changed or dropped. `edit_task`: a `Replaces item 1: …` item on T6; T7's done-when rewritten and `depends` on T5 | needs-you | building | blocked | planned |
| 9 | Organiser | Tells T6 to commit and wait, `move_task(T6, "blocked", "design changed: waits for T5")`, then adds `docs/design.md` to T5's `files` | needs-you | blocked | blocked | planned |
| 10 | Organiser | `move_task(T5, "building", "design changed: …")`; T5 is told to write and commit the doc first, then the code | building | blocked | blocked | planned |
| 11 | Organiser | `move_task(T7, "planned", "design settled")`; note `handed back`. T7 isn't ready until T5 is `done` | building | blocked | planned | planned |
| 12 | Organiser | T5 is built, reviewed and merged as usual. T7 is now ready and starts as any task does | done | blocked | planned | planned |
| 13 | Organiser | `move_task(T6, "building", "T5 is merged")`; T6 rebases, reads the new doc and builds on real events | done | building | planned | planned |

(T8's stage moves once it starts; the design doesn't touch it.)

**When you're asked** (say `autonomy = "careful"` and T6 is medium), step 7 is different: the organiser calls `ask("Change the design T5 found wrong? …")` with no task (Q14), `decide("pass", …)` on it, `answer(Q12, "not settled yet: the person is asked in Q14")`, `move_task(T5, "building", …)` and `move_task(T5, "blocked", "design in question: Q14")`. T5 and T7 are `blocked`, T6 is `building` and waits to merge.

| You answer | Then |
|---|---|
| Yes | Steps 8 to 13; at step 10 T5 goes from `blocked` back to `building` |
| No | The design is kept: T7 goes back to `planned` and T6 is told to go on, if they can be built on it; T5 stays `blocked` until you say what it should do. Another report about that part asks you nothing new |

### Other cases
| Case | What happens |
|---|---|
| Conveyor off | The same hold and proposal; you're always asked. No `decide` calls |
| Paused | Checked, held, proposed and settled; the work is handed back on the first turn after `/hive:resume` |
| The organiser's folder isn't the project | No difference: it uses the project root for the note and git, as everywhere |
| A new organiser session midway | Reads every `design-T*.md` and carries on from its state |
| The report doesn't hold up | Answered or queued like any other question; nothing is held |
| hived refuses a `decide` | It is yours: the organiser asks |
| hived refuses a doc in T5's `files` | T5 waits until the running task that has the doc is `done` |
| The app refuses a start, or there's no app | As for any start; in a terminal the messages to children are printed for you to paste |
| You answer the `Design:` question before the organiser has settled it | No keeps the design, and nothing more is asked. Yes has it looked into, and you're asked about the change itself only if the organiser may not settle it |
| Two tasks report the same design | One note; the second task's question is closed and it waits in `blocked` for the same decision |
| Two designs hold one task | It stays `blocked` until both designs are settled, and any task it waits for is merged |
| T6 already waiting to merge | It waits while the note is open. If it has to change, it goes to `building`, then `blocked` until T5 is merged |
| No organiser | The building session gets the proposal, asks you once, holds the tasks that rely on it, and carries on with its own; `/hive:organise` updates and frees the others |

## In the app, or in a terminal
- **Claude desktop app:** when the organiser session has the app's session tools, it starts each child with `start_session` (fresh context, `cwd` set to the project root only when the organiser runs somewhere else, so the worktree is cut from the project's own repo; from the root it is left out, because the app can refuse it, its own worktree from the default branch, branch `t<n>-<slug>` plus the app's prefix and suffix, titled with the child's name, the brief as its prompt), finds children with `list_sessions` by title, renames itself `{Project} : Organiser`, and archives merged children with `archive_session`. A child's report reaches the organiser by itself when the child ends its turn.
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
The [gate](hooks.md) judges only its own session's work: each worktree has its own git dir (so the `hive-agents-running` marker and `.git/hive-hooks/` are per worktree), the retry counter is per session, and `git status` sees only that worktree's files. `/hive:merge` re-runs the checks on the default branch after each merge. A child's gate should never report another child's files; no check of that across a real run is recorded.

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
- Real child sessions have run. hive's own tasks are built by child sessions the organiser starts and whose branches it merges, against a live hived. No run of the terminal path (the commands printed for each child, above) is recorded.
- [When the design is wrong](#when-the-design-is-wrong) was walked through against the [contract](../hived-contract.md#stage-moves), not run with live sessions.
