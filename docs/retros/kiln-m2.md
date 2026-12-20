# Retro: kiln, 2026-12-20 to 2026-12-20 (milestone M2)

period: 2026-12-20T15:32:09Z to 2026-12-20T19:29:35Z (3h 57m); source: live hived events route (read only); 438 events (ids 1–440; 273 and 274 are missing from the route's answer, so the counts may be short by two). No start given, so from the first event. Numbers from skills/retro/stats.jq over the route's events.

## Tasks

| Task | Now | building | verifying | review | needs-you | gate runs attributed (fail/gave up) | findings H/M/L | sent back |
|---|---|---|---|---|---|---|---|---|
| T2 | done | before window | 0s | 6m | 0s (manual wait began before window) | 10 (0/0) | 0/2/7 | no |
| T3 | done | 4m | 0s | 2m | 3m manual-check | 1 (0/0) | 0/0/0 attributed; 1/4/2 unattributed | no |
| T4 | done | 2m | 0s | 2m | 2s merge | 0 attributed (its stage says "gate passed (168 tests)", no gate.run between claim and verifying) | 0/0/0 | no |
| T5 | done | 16m | 0s | 1h 15m (71m of it with the session closed) | 39s merge | 0 attributed | 0/7/5 | yes, 18:03:26, reason "review" (no detail) |
| T6 | building, still | 1h 21m (session closed 18:10–19:27) | - | - | - | 0 attributed | - | no |
| T7 | done | 16m | 4s | 1h 15m (71m of it with the session closed) | 38s merge | 0 attributed | 0/0/0 attributed; 2/6/7 unattributed | yes, 18:03:14 (8 failing tests + mediums) |
| T8 | building, still | 1h 22m (session closed 18:10–19:27) | - | - | - | 0 attributed | - | no |
| T9 | done | 11m | 0s | 1h 18m (71m of it with the session closed) | 45s merge | 0 attributed | 0/0/0 (tester never reported) | no |
| T10 | building, still | 1h 24m (session closed 18:10–19:27) | - | - | - | 0 attributed | - | no |
| T11 | done | 5m | 0s | 5m | 3m merge | 0 attributed | 0/0/0 tagged T11 after its merge (see T12); 0/1/4 unattributed | no |
| T12 | done | 7m | 0s | - | 2m manual-check | 0 attributed | 0/2/2, tagged T11 by the events (T12 ran on T11's branch; logged 16:55:57, 5 s after T12's tester stopped, T11 merged at 16:49) | no |
| T14 | done | 6m | 3s | none recorded | 8m manual-check | 0 attributed | 0/1/4 (logged while in needs-you) | no |

T1 and T13 have no events in the window (T1 finished before it). Totals: 57 findings (3 high, 23 medium, 31 low); 30 on tasks, 27 with no task (T3 7, T7 15, T11 5). The stats show findings [] for T3 and T7, so their counts above come from the events file; T11's 4 tagged findings are counted under T12.

## Waiting on you

- Total in needs-you: 19m 37s (from the events; the stats round each wait to the minute). No wait is still open at 19:29:35.
- manual-check: 14m 16s (T14 8m 42s, T3 3m 23s, T12 2m 11s). These are the only human waits.
- merge: 5m 21s (T11 3m 17s, T9 45s, T5 39s, T7 38s, T4 2s, T2 and T3 0s). The organiser does the merge, so these are organiser latency, not waits on the person.
- answer: 0. gate-exhausted: 0. T2's manual check began before 15:32 and is not counted.

## Gates and reviews

- Gate: 50 gate.run events, 50 pass, 0 fail, 0 gave up. 39 of the 50 have no task: 38 with branch "main", including every run from a claude/* worktree, and 1 (16:28:32) on t3-hotkeys-config, whose owner lookup also failed. No gate.run carries a claude/* branch. Per-task gate counts for T4 to T14 are unknown, not zero.
- Implementers: 13 agent.stop with role implementer. 11 have a gate.run in the same session within 90 s. Two do not: 16:52:38 and 17:54:34, both session 3e59fc4d. The 17:54 run came after T12 was done, and no event says what it was for.
- Sessions closed twice: all six at 16:49:56 (T5, T7 and T9's three resumed at 18:01:13–14, and their reviewers and testers then finished at 18:02–18:03), and T6, T8 and T10's at 18:10:42 (resumed 19:27:42–44; implementers restarted, T10's stopped at 19:28:34 after a gate pass). Of the other three, 3e59fc4d resumed at 16:50 and ended at 17:59:16, 99eaa20e resumed at 16:50 and closed again 18:10:41–18:12:27, and 2b3b1bcf (T14's) never resumed.
- One agent lost: tester a08fe59aee (T9) started at 16:46:59 and never stopped. T9 reached needs-you at 18:04:47 with no tester result recorded. T6 and T8 never passed a gate.
- Sent back once each (T5, T7) at 18:03. Each went back to review about 3m 40s later and, from its gate pass, review → needs-you (merge) in 0 to 4 s. No reviewer or tester started after 18:03 on either.
- Findings on done tasks: all 23 mediums and 3 highs are on tasks now done. Git log on kiln main has "review fixes" commits for T1, T2, T3, T5, T7, T9, T11, T12, T14, so fixes were made. The events never record a resolution. T2 merged 2 min after its 2 mediums. T3 merged 3 min after its high and 4 mediums, with no re-review.
- Tester tests committed as ignored: T3 7075c30 (2 ignored), T5 2295147 (5 ignored "as bugs").
- Same class in two tasks: NaN/inf handling (T5 NaN CPU sort, T7 NaN/inf layout bounds).

## Friction with hive

- Q1 board rules: fixed (## Rules section).
- Q2 overlap ignores depends-ordered tasks: fixed.
- Q3 manual items before review: fixed. Q9 (open): move_task out of needs-you does not check unticked manual items; T2 was moved with both unticked.
- Q4 build creates the branch: fixed for main only. Four of 11 claims ran on another task's branch (see Lesson 3).
- Q5 serial_files: fixed. Q6 planner globs: fixed.
- Q7 stop gate during review: fixed by the hive-reviewing marker.
- Q8 SubagentStop gating: fixed; first real build still to confirm from .git/hive-hooks/.
- Q10 (open): agents lost when sessions close; here one was (T9's tester), the others resumed (Lesson 2).
- Not in the questions: T3 and T4 notes say the running hived refused review to done, so two merges went by hand.

## Proposed lessons

Agreed by the person and recorded in [docs/lessons.md](../lessons.md), where the file links are.

### 2026-12-20: kiln M2: tasks merged after review fixes with no second review
- What happened: kiln's T5 and T7 were sent back from review at 18:03 (T5 with 7 mediums; T7 with 2 highs, 6 mediums and 8 failing tester tests). After the fixes each passed the gate and went review → needs-you (merge) in 0–4 s; no reviewer or tester ran after 18:03. T2 and T3 merged 2–3 min after their findings (1 high, 6 mediums between them) with no re-review.
- Why: a send-back returns to `building`, and nothing requires a new review pass before the merge.
- What changed in hive: nothing yet. Proposed: review and stages require a fresh reviewer and tester pass after a send-back; merge refuses while the latest review has an open high or medium finding.

### 2026-12-20: kiln M2: sessions closed mid-review, and one agent was lost
- What happened: all six kiln sessions closed at 16:49:56. T5, T7 and T9's sessions resumed at 18:01 and T5 and T7's reviewers and testers then finished, so about 71 min of their 1h 15m–1h 18m in `review` was closed sessions; T6, T8 and T10's `building` time likewise includes 18:10–19:27. One agent was lost: T9's tester (started 16:46:59) never reported, and T9 went to merge without its result. Kiln's open Q10 is about this.
- Why: stage time is wall-clock time whether or not a session is open, and after a resume nothing checks that every agent a skill started has reported back.
- What changed in hive: nothing yet. Proposed: show time with no open session apart from stage time (status, organise report, stats.jq); review records the agent ids it started, and after a resume re-runs any that never reported before moving the task. An agent counts as lost only if no stop follows its session's resume, not on `session.end`: most agents carry on after one.

### 2026-12-20: kiln M2: new tasks claimed on another task's branch
- What happened: 4 of 11 claims ran on the previous task's branch: T12 on T11's, T8 on T7's, T10 on T9's, T6 on T5's. T6 and T8 never passed a gate; T12 went done on T11's branch, and its review findings were logged as T11's.
- Why: Q4 made `/hive:build` create a branch only when the session is on main; a session that finished a task keeps its branch for the next claim.
- What changed in hive: nothing yet. Proposed: build checks before claiming that the branch is this task's (or makes one) and stops if it holds another task's commits.

### 2026-12-20: kiln M2: gate runs not attributed to tasks
- What happened: 39 of 50 `gate.run` events have no task: 38 record branch `main`, including every run from a `claude/*` worktree, and 1 is on `t3-hotkeys-config`. 10 tasks show no gate runs, so per-task gate counts can't be trusted. 2 of 13 implementer stops (16:52:38, 17:54:34) had no gate run within 90 s.
- Why: `hive_event` in events.sh takes the branch from `$PROJECT_DIR` (the main checkout, not the hook's worktree), and maps branch to task through the `owner:` lines of `.hive/board.md`, which failed even for `t3-hotkeys-config`.
- What changed in hive: nothing yet. Proposed: events.sh takes the branch from the hook input's `cwd` and maps it to the task through hived's claim branch, with a test that a gate in a `claude/t5-*` worktree records T5. Follows the SubagentStop lesson in lessons.md.

### 2026-12-20: kiln M2: the retro counted merges as waiting on you
- What happened: kiln's 19m 37s in needs-you included 5m 21s of `merge` waits, which are the organiser's time, not the person's; T2's wait begun before the window wasn't counted, and summing the stats' per-wait minutes gave 18m 04s.
- Why: stats.jq groups every needs-you reason as a wait on the person and gives only rounded per-wait times, no totals.
- What changed in hive: nothing yet. Proposed: stats.jq reports `merge` as organiser time, "waiting on you" as manual-check, answer and gate-exhausted only, with exact totals per reason; retro says waits begun before the start aren't counted.
