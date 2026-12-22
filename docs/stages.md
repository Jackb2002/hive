# Contract: stages

[← plan](../PLAN.md)

The route every task takes. The board, hived and the dashboard all use these names. **Changing them is a breaking change.**

```
backlog → spec → planned → building → verifying → review → needs-you → done
                    ▲
                    └── any stage but `done` can go to `blocked`, and back when unblocked
```

| Stage | Meaning | Owner | Moves on when |
|---|---|---|---|
| `backlog` | An idea, not yet specified | You | Someone writes a spec |
| `spec` | Spec being written or reviewed | Lead | Spec linked and approved |
| `planned` | On the board with dependencies and file limits. **Ready** = planned with every dependency `done` | Lead (planner) | An agent claims it |
| `building` | An agent is working on it in its own worktree | Senior | The gate (lint + tests) lets the agent finish: it passed, or its retries are used up |
| `verifying` | The gate's result is in: a short step before the next stage. The gate itself runs while the task is in `building` | `/hive:build` | Passed → `review`, or `needs-you` if [manual items](board-format.md#manual-items) are unticked; retries used up → `needs-you` |
| `review` | Reviewer and tester agents on the diff | Lead + Junior | No blocking findings (critical or high, or a failing tester test). Blocking findings → back to `building`. Clean → `needs-you` (merge). `/hive:merge` then merges with or without your approval, depending on `[workflow] needs_you` |
| `needs-you` | Waiting for a person: manual checks, merge, decision, answer or permission | You | You act: manual checks ticked → `review`; merged → `done`; sent back, or a merge that conflicts or fails its checks → `building` |
| `done` | Merged | — | — |
| `blocked` | Can't continue; the reason is recorded | Whoever unblocks it | Reason cleared |

## Why `needs-you` is a stage
Everything that waits for a person shows up in one place, and the time tasks spend there is the main measure of how well the factory runs. See [what you're needed for](components/dashboard.md#needs-you).
