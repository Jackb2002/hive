# Lessons log

[← plan](../PLAN.md)

One entry per failure that changed hive. Newest first.

## Template
```
### YYYY-MM-DD: <short title>
- What happened:
- Why:
- What changed in hive: (file links)
```

<!-- entries below -->

### 2026-12-20: kiln M2: tasks merged after review fixes with no second review
- What happened: kiln's T5 and T7 were sent back from review at 18:03 (T5 with 7 mediums; T7 with 2 highs, 6 mediums and 8 failing tester tests). After the fixes each went review → needs-you (merge) in 0–4 s; no reviewer or tester ran after 18:03. ([retro](retros/kiln-m2.md))
- Why: a send-back returns to `building`, and nothing requires a new review pass before the merge.
- What changed in hive: nothing yet. Proposed: [review](../skills/review/SKILL.md) and [stages](stages.md) require a fresh reviewer and tester pass after a send-back; [merge](../skills/merge/SKILL.md) refuses while the latest review has an open high or medium finding.

### 2026-12-20: kiln M2: review and implementer agents died silently
- What happened: T5, T7 and T9 sat in `review` 1h 15m–1h 18m with no events from 16:49 to 18:01; the implementers for T6, T8 and T10 never stopped after the sessions ended at 18:10, and T9's tester never reported. Same cause as kiln's open Q10. ([retro](retros/kiln-m2.md))
- Why: an `agent.start` with no `agent.stop` is never treated as a death, and a session that ends or resumes leaves the gate's marker set.
- What changed in hive: nothing yet. Proposed: hived records `agent.died` (a new numbered migration in `hived/migrations/`) for open agents on `session.end` or resume, shown by [status](../skills/status/SKILL.md) and [organise](../skills/organise/SKILL.md) report; [review](../skills/review/SKILL.md) writes the marker with a timestamp and the agent ids.

### 2026-12-20: kiln M2: new tasks claimed on another task's branch
- What happened: 4 of 11 claims ran on the previous task's branch: T12 on T11's, T8 on T7's, T10 on T9's, T6 on T5's. T6, T8 and T10 never passed a gate; T12 went done on T11's branch. ([retro](retros/kiln-m2.md))
- Why: Q4 made `/hive:build` create a branch only when the session is on main; a session that finished a task keeps its branch for the next claim.
- What changed in hive: nothing yet. Proposed: [build](../skills/build/SKILL.md) checks before claiming that the branch is this task's (or makes one) and stops if it holds another task's commits.

### 2026-12-20: kiln M2: gate runs not attributed to tasks
- What happened: 39 of 50 `gate.run` events have no task and branch `main`, including every run from a `claude/*` worktree, so per-task gate counts can't be trusted. 2 of 13 implementer stops (16:52:38, 17:54:34) had no gate run within 90 s. ([retro](retros/kiln-m2.md))
- Why: the gate takes its branch from the main checkout rather than the worktree the hook runs in, or the branch-to-task mapping doesn't match `claude/t<n>-…`; the events can't tell which.
- What changed in hive: nothing yet. Proposed: [gate.sh](../scripts/gate.sh) and [lib.sh](../scripts/lib.sh) resolve the branch from the hook's worktree and map it to the task, with a test that a gate in a `claude/t5-*` worktree records T5. Follows the SubagentStop lesson below.

### 2026-12-20: kiln M2: the retro counted merges as waiting on you
- What happened: kiln's needs-you total of 18m 04s included 5m 04s of `merge` waits, which are the organiser's time, not the person's; T2's wait begun before the window wasn't counted. ([retro](retros/kiln-m2.md))
- Why: [stats.jq](../skills/retro/stats.jq) groups every needs-you reason as a wait on the person.
- What changed in hive: nothing yet. Proposed: [stats.jq](../skills/retro/stats.jq) reports `merge` as organiser time and "waiting on you" as manual-check, answer and gate-exhausted only; [retro](../skills/retro/SKILL.md) says waits begun before the start aren't counted.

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

