# Hooks: quality gates

[← plan](../../PLAN.md)

Wired in `hooks/hooks.json`; logic in `scripts/`. Every script does nothing when the project has no `hive.toml`. The scripts are written for macOS, Linux and Windows (Git's bash); the current version has only been run on Windows. Paths are compared as Git Bash spells them both ways (`/tmp` and `/c/…/Temp`), git is run from inside the project folder, and `session_id` is cut by `jq`, not bash. Their tests (`scripts/test-*.sh`, helpers in `scripts/testlib.sh`) find Python as `python3` or `python` and print `SKIP:` with the reason for what a system can't do. Hooks also send [events](../events.md) through `scripts/events.sh`: each one is POSTed to hived at `http://127.0.0.1:7473/events`, and appended to `.hive/events.jsonl` instead if hived isn't running or doesn't answer 2xx. The request can't slow a hook down: 0.25 s to connect, 1 s in all, no retries, errors ignored. `HIVE_PORT` overrides the port (tests, or a hived on another port).

Hooks never read the board (there's no board file since T24). An event is sent with the session's `branch` and no `task`; hived fills in the task whose open claim is on that branch, when there is one ([contract](../hived-contract.md#the-board-lives-in-hived-t24)).

| Hook | Event | Script | Behaviour |
|---|---|---|---|
| Lifecycle | `SessionStart`, `SessionEnd`, `SubagentStart` | `scripts/lifecycle.sh` | Only sends `session.start`, `session.end` and `agent.start` events. Prints nothing and always exits 0 |
| Format | `PostToolUse` on Edit / Write / MultiEdit | `scripts/post-edit.sh` | Runs `checks.on_edit`. On failure, sends the output to Claude (exit 2) |
| Gate | `Stop`, `SubagentStop` | `scripts/gate.sh` | Gates the main session and the `implementer` subagent; other subagents (reviewer, tester) aren't gated. Skips the main session while background agents run: `background_tasks` in the hook input, or the `hive-agents-running` marker `/hive:build` and `/hive:review` put in the git dir (ignored after 60 min). Skips both while the project is paused (see [Pause](#pause)). Skips if there is nothing to check: no uncommitted changes, and no commits since the session began that the default branch lacks and that haven't passed. Otherwise takes a [slot](#one-gate-at-a-time) and runs `checks.on_stop`; on failure blocks the stop and sends the errors back (exit 2). After `max_stop_retries` blocks it lets the agent stop, so it can't loop forever. Events: `gate.run` each time the checks run, `needs-you` (`gate-exhausted`) when it gives up, `agent.stop` whenever it lets a subagent stop. `.hive/events.jsonl` doesn't count as a change |

## Which copy they check
The hooks work on the session's own copy of the project. The desktop app gives a session in a linked worktree the **main checkout** as `CLAUDE_PROJECT_DIR`; the worktree is only in the hook input, as `cwd`, and that follows the session's `cd`. So `hive_use_session_dir` in `scripts/lib.sh` picks the copy:

1. `SessionStart` writes down where each session began, and at which commit, in `hive-hooks/session-<id>` in the git common dir. When the session ends the file becomes `ended-<id>`, so another session can take the worktree over; both go after 30 days. A session that began in a worktree is checked there, wherever it is standing.
2. Any other session is checked in the worktree it is in now, unless another session began in that one: an organiser looking around in a child's worktree isn't held up by the child's unfinished work.
3. Else `CLAUDE_PROJECT_DIR`, as in a terminal session started inside a worktree.

`checks.on_edit` runs in the copy the edited file is in. Settings come from that copy's `hive.toml`, and events carry its branch; events that can't be sent still go to the `.hive/events.jsonl` of the folder in `CLAUDE_PROJECT_DIR`, the one hived imports.

**What has passed** is written to `hive-hooks/passed` in the worktree's git dir: the id of the files that were checked (a git tree, uncommitted ones included) and when. A failed run removes it and leaves `hive-hooks/failed`, with the id of the files that failed, so a new session in that worktree still has to answer for a failing commit. Committing those same files doesn't run the checks again; any other change does. `scripts/gate-passed.sh` answers whether the files as they are now have passed, and `/hive:build` asks it before it writes `gate passed` on a task.

The `scripts/test-gate-worktree*.sh` tests cover this with the input the app really sends.

## One gate at a time
Test runs from several sessions slow each other down, so the stop gates take turns: `[checks] max_parallel` in [`hive.toml`](../config.md) (1 if unset) says how many `on_stop` runs may go at once, counted across every project on the machine. Only real runs queue: every skip above (pause, background agents, nothing to check, no `on_stop`) comes first.

hived keeps the queue in memory (`hived/src/gate_queue.rs`), first come, first served. The one at the head gets a slot when fewer gates are running than its own `max_parallel`.

- `POST /gate` `{id, project, branch?, session?, agent?, max_parallel, state: "waiting"|"running", since?}` asks for a slot, and is also the heartbeat (every 2 s). Answer: `{granted, position, running, since}`; `position` is the place among the waiting, `since` is when the gate joined (sent back so it keeps its place).
- `POST /gate/release` `{id}` gives the slot, or the place, back. Neither route needs a token (hooks have none); both check `Host`.

**While it waits** the gate prints `hive gate: gate queued, 2nd in line` to stderr (live in a terminal; as a hook, whose output is only read at the end, when it exits, after any errors). Claude Code shows the hooks' `statusMessage` meanwhile, and a gate that waited and passed says so in a `systemMessage`. The dashboard and panel show "gate queued, 2nd in line" or "gate running" on the card of the task claimed on the gate's branch (a gate on a branch with no claim is on no card). Pausing the project ends the wait; the checks don't run.

**It never blocks for good, and never lets an agent stop unchecked because of the queue:**
- No hived, a hived without the route, no `curl` or `jq`, or a scratch project with no `HIVE_PORT`: the checks run at once, without a slot. That includes a gate whose very first request falls in the seconds when no hived holds the port.
- hived is there but too busy to answer the first request: the gate tries for about 10 s, then runs without a slot, and says so.
- Still queued after 1800 s (`HIVE_GATE_WAIT`, seconds): the checks run without a slot, and the gate says so. The hooks' `timeout` is 3600 s (Claude Code's default, 600 s, would cancel the hook and let the agent stop unchecked), so about half an hour is left for the checks.
- hived stops answering while the gate is queued: it tries for 30 s (a hand-over can leave the port empty for 15), then runs without a slot, and says so.
- **After a crash:** when a gate is killed, its heartbeat notices within seconds and gives the slot back. If the heartbeat is gone too, the slot comes free once the gate hasn't been heard from for 30 s, plus the 5 s below. A slot is never held past 3600 s. A killed gate's `on_stop` processes may still be running after its slot is freed.
- **After a restart or hand-over** of hived, the queue starts empty: running gates are taken back on their next heartbeat, waiting ones rejoin in the same order, and nothing is granted for the first 5 s. So a gate started in the 5 s after hived starts waits out the rest of them. The same 5 s follow a running gate's lease running out, so one that only slept with the machine keeps its slot.
- A gate run by another gate's checks doesn't queue (`HIVE_GATE_SLOT` is set for `on_stop`).

`scripts/test-gate-queue.sh` runs real gates against hiveds of its own, and `scripts/test-gate-queue-edges.sh` tries odd input, signals and broken servers (about a minute each).

## Pause
One switch per project turns the checks off: the marker file `hive-paused` in the git common dir (the main checkout's `.git`, so every worktree sees it). Its content is one JSON line `{"since":"<UTC ISO>","by":"<dashboard|panel|skill>"}`; anything at that path (unreadable content, a directory, a symlink) means paused, to the gate and to hived alike, and resuming removes it. Pausing creates the marker exclusively, so two pauses at once write it once and never through a symlink; `GIT_DIR` in the environment is ignored. The gate reads it with no network call, so it works with or without hived.

- **While paused:** `gate.sh` prints `hive gate: paused (/hive:resume to turn checks back on); skipping on_stop.` to stderr and lets the stop through (exit 0) for both `Stop` and `SubagentStop` (a subagent still sends `agent.stop`). `checks.on_edit` is unchanged. `/hive:build` refuses to start, and `/hive:organise` starts no child; its report and merge forms still run.
- **Turn it on or off:** `/hive:pause` and `/hive:resume` (`scripts/pause.sh`), or the Pause / Resume button on the dashboard and in the panel (`POST /api/projects/{p}/pause` and `/resume` with the token). Each change sends one event, `project.paused` or `project.resumed` (`data.by`); doing it twice changes nothing. `GET /api/projects/{p}` carries `paused: {since, by}` while paused, read from the marker each time.
- `scripts/lib.sh` has `hive_paused_file` and `hive_paused` for scripts.

## What they keep
The stop gate also saves [task records](handover.md#task-records): the output of each failed check, a reviewing agent's last message, and the session's report. Saving one never changes what the gate checks, prints or decides, and never makes it fail; with hived down (or failing) it is kept in `.git` to send later.

## Things to watch for (log them in [lessons](../lessons.md))
- Slow test suites making every stop slow. Consider scoping tests to the task's crate.
- Agents weakening or deleting tests to get through the gate. The reviewer should flag this.
