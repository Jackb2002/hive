# Hooks: quality gates

[← plan](../../PLAN.md)

Wired in `hooks/hooks.json`; logic in `scripts/`. Every script does nothing when the project has no `hive.toml`. Hooks also append [events](../events.md) to `.hive/events.jsonl` through `scripts/events.sh`.

| Hook | Event | Script | Behaviour |
|---|---|---|---|
| Lifecycle | `SessionStart`, `SessionEnd`, `SubagentStart` | `scripts/lifecycle.sh` | Only sends `session.start`, `session.end` and `agent.start` events. Prints nothing and always exits 0 |
| Format | `PostToolUse` on Edit / Write / MultiEdit | `scripts/post-edit.sh` | Runs `checks.on_edit`. On failure, sends the output to Claude (exit 2) |
| Gate | `Stop`, `SubagentStop` | `scripts/gate.sh` | Gates the main session and the `implementer` subagent; other subagents (reviewer, tester) aren't gated. Skips the main session while background agents run: `background_tasks` in the hook input, or the `hive-agents-running` marker `/hive:build` and `/hive:review` put in the git dir (ignored after 60 min). Skips if the working tree has no changes. Otherwise runs `checks.on_stop`; on failure blocks the stop and sends the errors back (exit 2). After `max_stop_retries` blocks it lets the agent stop, so it can't loop forever. Events: `gate.run` each time the checks run, `needs-you` (`gate-exhausted`) when it gives up, `agent.stop` whenever it lets a subagent stop. `.hive/events.jsonl` doesn't count as a change |

## Things to watch for (log them in [lessons](../lessons.md))
- Slow test suites making every stop slow. Consider scoping tests to the task's crate.
- Agents weakening or deleting tests to get through the gate. The reviewer should flag this.
