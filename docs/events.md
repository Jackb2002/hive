# Contract: events

[← plan](../PLAN.md)

Every change in a project is an event: one JSON object per line. The dashboard is built entirely from events, so anything not sent as an event is invisible.

## Format
```json
{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"task.stage","task":"T3",
 "agent":"implementer","level":"senior","session":"…","branch":"wt/procmon",
 "data":{"from":"building","to":"verifying"}}
```
| Field | Required | Notes |
|---|---|---|
| `ts` | yes | UTC, ISO 8601 |
| `project` | yes | `project.name` from `hive.toml` |
| `kind` | yes | From the table below |
| `task`, `agent`, `level`, `session`, `branch` | when known | `agent` is the agent's name without the plugin prefix (`implementer`); `level` comes from the `model:` line of hive's own agents, so other agents (`Explore`) have none. Main-session events have no `agent` |
| `data` | no | Extra fields for that kind |

## Kinds
| Kind | Sent by | `data` |
|---|---|---|
| `session.start` / `session.end` | Hooks | `{source, model}` / `{reason}`, as Claude Code gives them (`source` is startup, resume, clear or compact) |
| `agent.start` / `agent.stop` | Hooks, skills | `{role, model, id}`: `id` pairs a start with its stop when agents run in parallel. `agent.stop` is only sent when the stop is allowed, not when the gate blocks it |
| `task.claim` / `task.release` | hived (MCP) | |
| `task.stage` | hived, skills | `{from, to, reason?}` |
| `merge.approved` | hived (v2) | `{note?}`: you approved the task's merge |
| `settings.changed` | hived (v2) | `{keys}` |
| `action.delivered` | hived (v2) | `{event, returned?}`: a session took the dashboard action `event` (or gave it back, `returned: true`); `session` names it |
| `project.paused` / `project.resumed` | hived, `/hive:pause`, `/hive:resume` | `{by}`: the [pause switch](components/hooks.md#pause) was turned on or off |
| `start.requested` | hived (T13) | `{}`: you dropped a ready `planned` card on Building; the organiser is asked to run `/hive:organise start`. Pending (a T17 action for the organiser) until the task is claimed |
| `task.tick` | hived (v1.1) | `{item, text, done}`: a done-when item ticked or unticked |
| `gate.run` | Gate hook | `{result: "pass"\|"fail", attempt, max, seconds}`: `attempt` counts from 1; a fail with `attempt` > `max` is the one where the gate gives up |
| `review.finding` | `/hive:review` | `{severity, file, summary}` |
| `question.open` / `question.answered` | `/hive:ask`, hived | `{id, text}` |
| `needs-you` | Anything | `{reason}`: manual-check, merge, decision, answer, permission, gate-exhausted |
| `tool.use` | Hooks (optional, noisy) | `{tool}` |

## Where events go
- **Before hived exists:** appended to `.hive/events.jsonl` in the project by `scripts/events.sh` (needs `jq`, which macOS has at `/usr/bin/jq`). Skills send theirs (`task.stage`, `needs-you`, `question.open`, `review.finding`) through `scripts/event.sh <kind> [data] [task]`. `task` defaults to the board task whose `owner` is the current branch. Worktrees each have their own copy, which is the same problem the board has. Projects should gitignore it. A hook never fails because of an event: if one can't be written, it's skipped.
- **With hived:** `scripts/events.sh` (so hooks and `event.sh` alike) POSTs each event to `http://127.0.0.1:$HIVE_PORT/events` (`HIVE_PORT` defaults to 7473); if hived isn't running, fails or answers anything but 2xx, the event goes to the file as above and hived imports it later. An event hived accepts too slowly (over 1 s) can end up in both.
