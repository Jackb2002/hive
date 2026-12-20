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

