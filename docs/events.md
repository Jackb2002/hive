# Contract: events

[← plan](../PLAN.md)

Every change in a project is an event: one JSON object per line. The dashboard is not built from events alone. It reads hived's tables (tasks, claims, questions, rules, agents) through `GET /api/projects/{p}`, and uses events for the log, the task timeline and live updates. A change with no event doesn't show live or in the log.

## Format
```json
{"ts":"2026-12-21T10:42:07Z","project":"kiln","kind":"task.stage","task":"T3",
 "agent":"implementer","level":"senior","session":"…","branch":"wt/procmon",
 "data":{"from":"building","to":"verifying"}}
```
| Field | Required | Notes |
|---|---|---|
| `ts` | yes | UTC, ISO 8601 |
| `project` | yes | `project.name` from `hive.toml`, in any language or with accents. A name with a double quote in it is refused: the hooks send no event and say so on stderr |
| `kind` | yes | From the table below |
| `task`, `agent`, `level`, `session`, `branch` | when known | `agent` is the agent's name without the plugin prefix (`implementer`); `level` comes from the `model:` line of hive's own agents, so other agents (`Explore`) have none. Main-session events have no `agent` |
| `data` | no | Extra fields for that kind |

## Kinds
| Kind | Sent by | `data` |
|---|---|---|
| `session.start` / `session.end` | Hooks | `{source, model}` / `{reason}`, as Claude Code gives them (`source` is startup, resume, clear or compact) |
| `agent.start` / `agent.stop` | Hooks, skills | `{role, model, id}`: `id` pairs a start with its stop when agents run in parallel. `agent.stop` is only sent when the stop is allowed, not when the gate blocks it |
| `task.claim` / `task.release` | hived (MCP) | |
| `task.stage` | hived | `{from, to, reason?}` |
| `merge.approved` | hived (v2) | `{note?}`: you approved the task's merge |
| `settings.changed` | hived (v2) | `{keys}` |
| `action.delivered` | hived (v2) | `{event, returned?}`: a session took the dashboard action `event` (or gave it back, `returned: true`); `session` names it |
| `project.paused` / `project.resumed` | hived, `/hive:pause`, `/hive:resume` | `{by}`: the [pause switch](components/hooks.md#pause) was turned on or off |
| `start.requested` | hived (T13) | `{}`: you dropped a ready `planned` card on Building; the organiser is asked to run `/hive:organise start`. Pending (a T17 action for the organiser) until the task is claimed |
| `task.tick` | hived (v1.1) | `{item, text, done, by?}`: a done-when item ticked or unticked; `by: "organiser"` when conveyor checked it |
| `task.files` | hived (`widen_files`, and a yes to its question) | `{added, why}`: the globs that joined a claimed task's `files`, and why it asked; `removed` lists those taken out again when you send back the yes that added them. One posted to `POST /events` or read from an events file is marked `unverified` and doesn't count |
| `task.added` | hived (T24) | `{title}`: `add_task` (or the dashboard's New task) put a task on the board. One you add on the dashboard is an action for the organiser (T17) while conveyor is on, until hive has rated it (T37); ones added before hived's upgrade to T37 are not |
| `task.edited` | hived (T24) | `{fields}`: the names of the fields `edit_task` changed; none is sent when nothing changed |
| `task.removed` | hived (T24) | `{title}`: `remove_task` took the task off the board; its id is never given out again |
| `rules.changed` | hived (T24) | `{count}`: `set_rules` replaced the board's rules (`count` of them). The only board event with no `task` |
| `organiser.decided` | hived (T21, `decide`) | `{action, reason, question?, item?, text?, risk?, was?, asks?}`: the organiser made a call for you, `action` one of start, merge, answer, tick, settle, pass, rate (T37: the task's new `risk`, what it `was`, and `asks` when it must always ask). `agent` is `organiser` |
| `decision.returned` | hived (T21) | `{event, action, note?}`: you sent back the decision with that event id; its task asks you about everything from then on, until you set or clear its risk. An action for the organiser (T17) |
| `gate.run` | Gate hook | `{result: "pass"\|"fail", attempt, max, seconds}`: `attempt` counts from 1; a fail with `attempt` > `max` is the one where the gate gives up |
| `review.finding` | `/hive:review` | `{severity, file, summary}` |
| `question.open` / `question.answered` | hived (`ask`, `answer`, `widen_files`) | `{id, text}`; hived answers a `widen_files` question itself once the task has its files |
| `needs-you` | Anything | `{reason}`: manual-check, merge, decision, answer, permission, gate-exhausted |
| `tool.use` | Hooks (optional, noisy) | `{tool}` |

## Where events go
- **Board events** (`task.*`, `rules.changed`, `question.*`, and the `needs-you` a move sends, `organiser.decided`, `decision.returned`) are written by hived itself, in the same transaction as the change, when a tool or a dashboard route makes it. Skills never send them.
- **Hook and skill events** (`session.*`, `agent.*`, `gate.run`, `needs-you` from the gate, `review.finding`) go through `scripts/events.sh` (hooks) and `scripts/event.sh <kind> [data] [task]` (skills), which POST each one to `http://127.0.0.1:$HIVE_PORT/events` (`HIVE_PORT` defaults to 7473). Neither reads the board: an event with a `branch` and no `task` gets the task whose open claim is on that branch, filled in by hived. If hived isn't running, fails or answers anything but 2xx, the event is appended to `.hive/events.jsonl` in the project (needs `jq`, which macOS has at `/usr/bin/jq`) and hived imports it later. An event hived accepts too slowly (over 1 s) can end up in both. Worktrees each have their own copy of the file; projects should gitignore it. A hook never fails because of an event: if one can't be written, it's skipped.

## Not events: task records
The [task records](components/handover.md#task-records) hooks and skills save (`POST /records`) are not events: no event carries their text, and they never go to `.hive/events.jsonl`.

## Not an event: the gate queue
The stop gates' [queue](components/hooks.md#one-gate-at-a-time) is live state in hived, not stored events: `gate.run` still marks each run, and its `seconds` is the checks' own time, not the wait. `GET /api/projects/{p}` lists `gates` (`{branch?, agent?, state: "waiting"|"running", position, task?}`, running first) only while there are any. When they change, the project's stream sends `event: gate` with `data: {"kind":"gate.queue"}` and no `id`, so `after=` is untouched: a client reads the project again, and an older one ignores it.
