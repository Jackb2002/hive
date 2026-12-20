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
| `task`, `agent`, `level`, `session`, `branch` | when known | |
| `data` | no | Extra fields for that kind |

## Kinds
| Kind | Sent by | `data` |
|---|---|---|
| `session.start` / `session.end` | Hooks | |
| `agent.start` / `agent.stop` | Hooks, skills | `{role, model}` |
| `task.claim` / `task.release` | hived (MCP) | |
| `task.stage` | hived, skills | `{from, to, reason?}` |
| `gate.run` | Gate hook | `{result: "pass"\|"fail", attempt, max, seconds}` |
| `review.finding` | `/hive:review` | `{severity, file, summary}` |
| `question.open` / `question.answered` | `/hive:ask`, hived | `{id, text}` |
| `needs-you` | Anything | `{reason}`: manual-check, merge, decision, answer, permission, gate-exhausted |
| `tool.use` | Hooks (optional, noisy) | `{tool}` |

## Where events go
- **Before hived exists:** appended to `.hive/events.jsonl` in the project. Worktrees each have their own copy, which is the same problem the board has.
- **With hived:** hooks send them to hived (local HTTP); if hived isn't running, they fall back to the file and hived imports it later.
