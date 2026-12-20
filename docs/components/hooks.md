# Hooks: quality gates

[← plan](../../PLAN.md)

Wired in `hooks/hooks.json`; logic in `scripts/`. Both scripts do nothing when the project has no `hive.toml`.

| Hook | Event | Script | Behaviour |
|---|---|---|---|
| Format | `PostToolUse` on Edit / Write / MultiEdit | `scripts/post-edit.sh` | Runs `checks.on_edit`. On failure, sends the output to Claude (exit 2) |
| Gate | `Stop` | `scripts/gate.sh` | Skips if the working tree has no changes, or while `/hive:review` agents are running (marker `hive-reviewing` in the git dir, ignored after 60 min). Otherwise runs `checks.on_stop`; on failure blocks the stop and sends the errors back (exit 2). After `max_stop_retries` blocks it lets the agent stop, so it can't loop forever |

## Things to watch for (log them in [lessons](../lessons.md))
- Slow test suites making every stop slow. Consider scoping tests to the task's crate.
- Agents weakening or deleting tests to get through the gate. The reviewer should flag this.
