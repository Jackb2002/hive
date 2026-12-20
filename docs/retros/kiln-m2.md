# Retro: kiln, 2026-12-20 (milestone M2)

period: 2026-12-20T15:32:09Z to 2026-12-20T19:29:35Z (3h 57m); source: live hived events route (read only); 438 events. No start given, so from the first event. Numbers from skills/retro/stats.jq over the route's events.

## Tasks

| Task | Now | building | verifying | review | needs-you | gate runs attributed (fail/gave up) | findings H/M/L | sent back |
|---|---|---|---|---|---|---|---|---|
| T2 | done | before window | 0s | 6m | 0s (manual wait began before window) | 10 (0/0) | 0/2/7 | no |
| T3 | done | 4m | 0s | 2m | 3m manual-check | 1 (0/0) | 0/0/0 attributed; 1/4/2 unattributed | no |
| T4 | done | 2m | 0s | 2m | 2s merge | 0 | 0/0/0 | no |
| T5 | done | 16m | 0s | 1h 15m | 39s merge | 0 attributed | 0/7/5 | yes, 18:03:26, reason "review" (no detail) |
| T6 | building, still | 1h 22m | - | - | - | 0 attributed | - | no |
| T7 | done | 16m | 4s | 1h 15m | 38s merge | 0 attributed | 0/0/0 attributed; 2/6/7 unattributed | yes, 18:03:14 (8 failing tests + mediums) |
| T8 | building, still | 1h 22m | - | - | - | 0 attributed | - | no |
| T9 | done | 11m | 0s | 1h 18m | 45s merge | 0 attributed | 0/0/0 (tester never reported) | no |
| T10 | building, still | 1h 24m | - | - | - | 0 attributed | - | no |
| T11 | done | 5m | 0s | 5m | 3m merge | 0 attributed | 0/3/6 (4 logged after merge) | no |
| T12 | done | 7m | 0s | - | 2m manual-check | 0 attributed | 0/0/0 | no |
| T14 | done | 6m | 3s | none recorded | 8m manual-check | 0 attributed | 0/1/4 (logged while in needs-you) | no |

T13 has no events. Totals: 57 findings (3 high, 23 medium, 31 low); 30 on tasks, 27 with no task (T3 7, T7 15, T11 5). The stats show findings [] for T3 and T7, so their counts above come from the events file.

## Waiting on you

- Total in needs-you: 18m 04s. No wait is still open at 19:29:35.
- manual-check: 13m 00s (T14 8m, T3 3m, T12 2m). These are the only human waits.
- merge: 5m 04s (T11 3m, T9 45s, T5 39s, T7 38s, T4 2s, T2 and T3 0s). The organiser does the merge, so these are organiser latency, not waits on the person.
- answer: 0. gate-exhausted: 0. T2's manual check began before 15:32 and is not counted.

## Gates and reviews

- Gate: 50 gate.run events, 50 pass, 0 fail, 0 gave up. 39 of the 50 have task null and branch "main", including every run from a claude/* worktree. No gate.run carries a claude/* branch. Per-task gate counts for T5 to T14 are unknown, not zero.
- Implementers: 13 agent.stop with role implementer. 11 have a gate.run in the same session within 90 s. Two do not: 16:52:38 and 17:54:34, both session 3e59fc4d. The 17:54 run came after T12 was done, and no event says what it was for.
- Three implementer agents never stopped: a8b4dd6ee6 (T6), a253a4aaa7 (T8), a4fd64901d (T10). Their sessions ended at 18:10:41 and resumed at 19:27 to 19:28. T6 and T8 never passed a gate.
- Tester a08fe59aee (T9) started at 16:46:59 and never stopped. T9 reached needs-you at 18:04:47 with no tester result recorded.
- Sent back twice (T5, T7). Each went review, building (18:03), fix commit, verifying, review, needs-you (merge) in 0 to 4 s. No reviewer or tester started after 18:03 on either.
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
- Q10 (open): review and implementer agents died silently; confirmed here (Lesson 2).
- Not in the questions: T3 and T4 notes say the running hived refused review to done, so two merges went by hand.

## Proposed lessons

### 2026-12-20: merged after review fixes with no second review
- What happened: T5 and T7 were sent back from review at 18:03 (T5 with 7 mediums; T7 with 2 highs and 6 mediums). Both were fixed, then went to review and straight to needs-you (merge) in 0 to 4 s. No reviewer or tester started after 18:03. T2 and T3 merged 2 to 3 min after findings, including 1 high and 6 mediums.
- Why: a send-back returns to building, and the merge does not require a new review pass.
- What should change in hive: skills/review/SKILL.md and docs/stages.md: a task sent back from review needs a new reviewer and tester pass before merge. skills/merge/SKILL.md: refuse the merge while the latest review.finding set has an open high or medium with no later review pass.

### 2026-12-20: review and implementer agents died silently
- What happened: review ran 1h 15m, 1h 15m and 1h 18m on T5, T7 and T9, with no events from 16:49 to 18:01 because the sessions restarted. Implementers for T6, T8 and T10 never stopped; those tasks have been building for 1h 22m to 1h 24m with no gate. Same cause as open Q10.
- Why: hived takes agent.start with no matching agent.stop and does not treat it as a death. Resume and session.end leave the stop gate's marker set.
- What should change in hive: hived (new numbered migration in hived/migrations/ for the new event kind agent.died): on session.end or on resume, mark every agent.start without an agent.stop as died, and show it in /hive:status and /hive:organise report (skills/status/SKILL.md, skills/organise/SKILL.md). skills/review/SKILL.md: write the marker with a timestamp and the agent ids.

### 2026-12-20: new tasks claimed on another task's branch
- What happened: 11 task.claim events, 4 on another task's branch: T12 on claude/t11, T8 on claude/t7, T10 on claude/t9, T6 on claude/t5. T6, T8 and T10 never passed a gate. T12 went done on T11's branch.
- Why: Q4 made /hive:build create a branch only when the session is on main. A session that already finished a task keeps its branch when it claims the next one.
- What should change in hive: skills/build/SKILL.md: before claiming, check that the current branch is this task's branch or create one, and stop if it holds another task's commits. Extends Q4.

### 2026-12-20: gate events not attributed to tasks, two implementer stops ungated
- What happened: 39 of 50 gate.run events have task null and branch main, including all runs from claude/* worktrees. 8 tasks show 0 gate runs. 2 of 13 implementer stops (16:52:38, 17:54:34) have no gate within 90 s. Gate pass/fail counts per task cannot be trusted.
- Why: the gate's task and branch come from the main checkout rather than the worktree, or the branch pattern (t<n>-) does not match claude/t<n>-. The events cannot tell which.
- What should change in hive: scripts/gate.sh and scripts/lib.sh: take the branch from the worktree the hook runs in and map it to the task through the board. Add a test in tests/ that a gate in a claude/t5-* worktree records task T5. Extends the 2026-12-20 SubagentStop lesson.

### 2026-12-20: the retro counted merges as waiting on you
- What happened: needs-you totals 18m 04s, of which 5m 04s is merge (organiser latency, 0 to 3 min) and 13m is manual-check. stats.jq reports them together as waits, and the retro missed T2's wait from before the window.
- Why: the stats group needs-you by reason but do not treat merge as organiser time, and events.sh starts at the first event.
- What should change in hive: skills/retro/stats.jq: report merge as organiser time and "Waiting on you" as manual-check, answer and gate-exhausted only. skills/retro/SKILL.md: say that a wait begun before the start is not counted.
