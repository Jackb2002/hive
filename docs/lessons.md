# Lessons log

[← plan](../PLAN.md)

One entry per failure that changed hive, or that the person agreed should change it (those say "nothing yet. Proposed:" until a task acts on them). Newest first.

## Template
```
### YYYY-MM-DD: <short title>
- What happened:
- Why:
- What changed in hive: (file links)
```

<!-- entries below -->

### 2026-12-22: conveyor's first real trial needed one yes to start its tasks (T34)
- What happened: in a scratch project with its own hived, conveyor started, merged and archived two tasks. It answered a question from the spec and sent one task back over a real bug, with nobody involved. But the app refused both starts until the person said "Start without cwd", so "no question asked" was not met.
- Why: `/hive:organise` always passes the project's folder as `cwd`, and the app refuses that when the organiser already runs there. A session also can't open one in another project, so the person had to open the trial's organiser.
- What changed in hive: nothing yet. Proposed, on the board: start without `cwd` from the project root, then run the trial again with a third task that starts only after a merge.
- Also seen, nothing yet: `agent.stop` events with an empty role; archived sessions whose worktrees and branches remain; `pause.sh` failing outside the project root, after which a merge went ahead; long questions overflowing their dashboard cards at 1024 px; `/hive:merge`'s "Merge T1: …" message against the project's commit style; and `/hive:review` not saying who commits the tester's edits, whether a child asks about low findings in conveyor mode, or which severity counts when two agents disagree.
- Seen in T31: the gate gives no sign that it is waiting or running, and doesn't record how long it queued.

### 2026-12-22: the gate skipped every task session in its own worktree
- What happened: hive recorded 2 gate runs on 2026-12-22, none after 16:25, while tasks were built and merged all evening. The conveyor trial (T34) recorded none, yet both its tasks moved on with the reason "gate passed". Tests did run, because sessions ran them by hand and the organiser ran them on `main`, but nothing enforced it.
- Why: the desktop app gives a session in a worktree the main checkout as `CLAUDE_PROJECT_DIR`. The gate looked there, found nothing changed and skipped. It also skipped committed work, and `/hive:build` wrote "gate passed" because the agent had finished, not because a pass was recorded. `checks.on_edit` formatted the main checkout too, and events carried its branch, which is the cause of the "gate runs not attributed to tasks" lesson below: many runs recorded before this probably checked the main checkout.
- What changed in hive: the hooks find the session's own worktree (`hive_use_session_dir` in [lib.sh](../scripts/lib.sh)), the gate checks commits that haven't passed and records which files did, and [build](../skills/build/SKILL.md) asks [gate-passed.sh](../scripts/gate-passed.sh) before it says so ([hooks](components/hooks.md#which-copy-they-check)). [test-gate-worktree.sh](../scripts/test-gate-worktree.sh) sends the input the app really sends; the older tests all set `CLAUDE_PROJECT_DIR` to the folder being checked, which hid this.

### 2026-12-20: kiln M2: tasks merged after review fixes with no second review
- What happened: kiln's T5 and T7 were sent back from review at 18:03 (T5 with 7 mediums; T7 with 2 highs, 6 mediums and 8 failing tester tests). After the fixes each passed the gate and went review → needs-you (merge) in 0–4 s; no reviewer or tester ran after 18:03. T2 and T3 merged 2–3 min after their findings (1 high, 6 mediums between them) with no re-review. ([retro](retros/kiln-m2.md))
- Why: a send-back returns to `building`, and nothing requires a new review pass before the merge.
- What changed in hive: nothing yet. Proposed: [review](../skills/review/SKILL.md) and [stages](stages.md) require a fresh reviewer and tester pass after a send-back; [merge](../skills/merge/SKILL.md) refuses while the latest review has an open high or medium finding.

### 2026-12-20: kiln M2: sessions closed mid-review, and one agent was lost
- What happened: all six kiln sessions closed at 16:49:56. T5, T7 and T9's sessions resumed at 18:01 and T5 and T7's reviewers and testers then finished, so about 71 min of their 1h 15m–1h 18m in `review` was closed sessions; T6, T8 and T10's `building` time likewise includes 18:10–19:27. One agent was lost: T9's tester (started 16:46:59) never reported, and T9 went to merge without its result. Kiln's open Q10 is about this. ([retro](retros/kiln-m2.md))
- Why: stage time is wall-clock time whether or not a session is open, and after a resume nothing checks that every agent a skill started has reported back.
- What changed in hive: nothing yet. Proposed: show time with no open session apart from stage time ([status](../skills/status/SKILL.md), [organise](../skills/organise/SKILL.md) report, [stats.jq](../skills/retro/stats.jq)); [review](../skills/review/SKILL.md) records the agent ids it started, and after a resume re-runs any that never reported before moving the task. An agent counts as lost only if no stop follows its session's resume, not on `session.end`: most agents carry on after one.

### 2026-12-20: kiln M2: new tasks claimed on another task's branch
- What happened: 4 of 11 claims ran on the previous task's branch: T12 on T11's, T8 on T7's, T10 on T9's, T6 on T5's. T6 and T8 never passed a gate; T12 went done on T11's branch, and its review findings were logged as T11's. ([retro](retros/kiln-m2.md))
- Why: Q4 made `/hive:build` create a branch only when the session is on main; a session that finished a task keeps its branch for the next claim.
- What changed in hive: nothing yet. Proposed: [build](../skills/build/SKILL.md) checks before claiming that the branch is this task's (or makes one) and stops if it holds another task's commits.

### 2026-12-20: kiln M2: gate runs not attributed to tasks
- What happened: 39 of 50 `gate.run` events have no task: 38 record branch `main`, including every run from a `claude/*` worktree, and 1 is on `t3-hotkeys-config`. 10 tasks show no gate runs, so per-task gate counts can't be trusted. 2 of 13 implementer stops (16:52:38, 17:54:34) had no gate run within 90 s. ([retro](retros/kiln-m2.md))
- Why: `hive_event` in [events.sh](../scripts/events.sh) takes the branch from `$PROJECT_DIR` (the main checkout, not the hook's worktree), and maps branch to task through the `owner:` lines of `.hive/board.md`, which failed even for `t3-hotkeys-config`.
- What changed in hive: fixed on 2026-12-22 (the entry above). It had been proposed that [events.sh](../scripts/events.sh) takes the branch from the hook input's `cwd` and maps it to the task through hived's claim branch, with a test that a gate in a `claude/t5-*` worktree records T5. Follows the SubagentStop lesson below.

### 2026-12-20: kiln M2: the retro counted merges as waiting on you
- What happened: kiln's 19m 37s in needs-you included 5m 21s of `merge` waits, which are the organiser's time, not the person's; T2's wait begun before the window wasn't counted, and summing the stats' per-wait minutes gave 18m 04s. ([retro](retros/kiln-m2.md))
- Why: [stats.jq](../skills/retro/stats.jq) groups every needs-you reason as a wait on the person and gives only rounded per-wait times, no totals.
- What changed in hive: nothing yet. Proposed: [stats.jq](../skills/retro/stats.jq) reports `merge` as organiser time, "waiting on you" as manual-check, answer and gate-exhausted only, with exact totals per reason; [retro](../skills/retro/SKILL.md) says waits begun before the start aren't counted.

### 2026-12-20: the implementer was never gated, and /hive:build had Q7's problem too
- What happened: kiln's Q8 pointed out that `/hive:build` runs the implementer in the background, so the main session's stop judged half-written code, as in Q7. Looking into it showed a bigger gap: a subagent finishing fires `SubagentStop`, not `Stop`, and hive only hooked `Stop`. So the implementer, the agent the gate exists for, was never gated.
- Why: v0 assumed one `Stop` event for every agent.
- What changed in hive: [gate.sh](../scripts/gate.sh) is wired to `SubagentStop` too and gates the `implementer` only (the tester's failing tests can be the point). For the main session it skips while `background_tasks` in the hook input lists a running subagent, with the marker (renamed `hive-agents-running`) as a fallback, which `/hive:build` now sets as well as `/hive:review`. The gate keeps each event's last input in `.git/hive-hooks/` so the real fields can be checked. ([hooks](components/hooks.md))
- Still to verify: the hook input fields come from the hooks docs; headless `claude` here can't sign in, so the first real `/hive:build` should confirm them from `.git/hive-hooks/`.

### 2026-12-20: the stop gate judged a tester's half-written file
- What happened: during `/hive:review` on kiln's T1, the main session stopped to report the reviewer's result while the tester was still writing `edge_cases.rs`. The gate ran clippy on the half-written file, used up attempt 1 of 3, and told the main session to fix a file another agent was editing.
- Why: the Stop hook runs on every stop of the main session and can't see running subagents; background agents make the main session stop more than once mid-review.
- What changed in hive: `/hive:review` creates a `hive-reviewing` marker in the git dir before starting its agents and removes it once both report back; [gate.sh](../scripts/gate.sh) skips while the marker exists and ignores one older than 60 minutes ([hooks](components/hooks.md)). Raised as Q7 in kiln's `.hive/questions.md`.

### 2026-12-20: kiln's first plan exposed five gaps in the board format
- What happened: planning kiln (13 tasks), the planner had to repeat a "don't touch Cargo.toml" rule in every task; the overlap rule flagged tasks that could never run together; six tasks had done-when items no test can check; `/hive:build` didn't make a branch; and parallel dependency changes would clash in `Cargo.lock`.
- Why: v0's board format only described single tasks, assumed every done-when item could be automated, and had no idea that some files (lock files) can only change one task at a time.
- What changed in hive: a `## Rules` section and `Manual check:` items in the [board format](board-format.md); overlap counted only between tasks that could run together; `serial_files` in [hive.toml](config.md); manual checks route to `needs-you` ([stages](stages.md)); `/hive:build` creates the task branch. Planner, implementer, reviewer and the plan, build and status skills updated. Raised as Q1–Q5 in kiln's `.hive/questions.md`.
- Follow-up (Q6): T1's globs didn't cover the tool `Cargo.toml` files its done-when needed, and it cited a version the linked doc didn't contain. The planner now checks globs against each done-when item and checks every cited fact exists.

