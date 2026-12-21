# Live dashboard (v1)

[← plan](../../PLAN.md)

A live control room for each project, served by [hived](hived.md). Open it in the desktop app's browser pane or a normal browser. Inside the app, the [panel mod](panel-mod.md) covers everything you act on; the dashboard keeps settings, the projects overview and the full event log.

```
 kiln ▾                                           3 agents active · 2 need you
┌ NEEDS YOU ───────────────────────────────────────────────────────────────┐
│ T4 diskmap: gate failed 3×, needs a decision    T2 app shell: ready to merge │
└──────────────────────────────────────────────────────────────────────────┘
 Ready      Building            Verifying           Review            Done
 T6 picker  T3 procmon          T5 clipboard        T2 app shell      T1 core
            Senior · sonnet     Senior · sonnet     Lead · opus
            wt/procmon · 12m    gate 2 of 3         2 findings
 Agents  Lead ●  Senior ●●  Junior ○                         Event log ▸
```

## Views
| View | Shows |
|---|---|
| **Projects** | Every hive project: agents active, tasks per stage, items needing you |
| **Board** | One column per [stage](../stages.md); cards show task, agent, level, branch, time in stage |
| **Needs you** | Pinned at the top; see below |
| **Agents** | Each agent with level, model, current task, and how long it's been working |
| **Task detail** | The task's spec link, done-when checklist, its full event timeline, gate results, review findings |
| **Event log** | Live list of events, filterable by task, agent or kind |
| **Flow** | Time spent per stage, gate pass rate, retries per task, time waiting for you |

## Needs you
Everything waiting for a person, oldest first. You're needed for:
| Reason | Example |
|---|---|
| Approve a plan | A new board from `/hive:plan` |
| Do manual checks | Click through a menu or hotkey the tests can't reach, then tick it |
| Answer a question | An agent or `/hive:ask` raised one |
| Grant a permission | Claude is waiting on an approval prompt |
| Decide after the gate gives up | Tests still failing after the retry limit |
| Approve a contract change | A task wants to change `kiln-core` |
| Merge | A reviewed branch is ready |

Everything else should flow without you. Time spent in this lane is the main measure of how well hive runs.

## Built with
Plain HTML and a small script served by hived; live updates from `/api/projects/{p}/stream`. No build step, so agents can change it easily.

## Actions (v2)
On needs-you items, cards and the task panel: tick a manual check, answer a question, approve a merge (with a note), send a task back to building, release a claim. Each sends the token from the page ([v2 contract](../v2-plan.md#safety-for-write-routes)); errors show hived's own text. A settings screen (`#/p/<project>/settings`) edits `hive.toml` with presets. `?demo` fakes the write routes in the page for trying the UI without a real project.

## Actions reach the session they're for (T17)
An action on the dashboard or in the panel is the person's word, given once. hived records it as an event; it then has to reach the session that acts on it, at once, without the person repeating it in that session's chat.

### Route chosen: hived keeps the ledger, the panel mod in each session pushes
- **hived** works out, for each action, which session it's for and keeps it **pending** until that session takes it. Taking it is one `POST`; a second take is refused (`409`), so an action is delivered once even when two sessions both qualify (two organiser windows). `GET /api/projects/{p}/deliveries` lists what's pending, with the words to deliver, so the dashboard and panel can show it on the card (they read it with each snapshot refresh).
- **The panel mod** ([panel-mod.md](panel-mod.md)) already runs inside every session in the desktop app and already follows the project's live stream. On each refresh it takes the pending actions meant for its own session (by session id, or "the organiser" when it's the organiser session) and submits each as a prompt into that session with `$.prompt.submit`: the engine queues it and starts a turn as soon as the session is idle. The model reads "The person approved T4's merge on the dashboard: merge it now with `/hive:merge T4`" and acts; nobody types anything there.

Why this one:
- **Push, not poll at the next stop.** A Stop or UserPromptSubmit hook only runs when the session is already doing something; an organiser idle at its prompt (the T7 case) never stops again, so a hook would wait for the person to type — exactly what we're removing. The mod is the only thing inside an idle session that can start a turn.
- **The ledger lives in hived, not the mod.** The mod in the session that's gone can't hold anything; hived can, so a session that has ended keeps its actions waiting (shown on the card) and gets them when it's resumed, and the dashboard (which has no session) still sees where each action stands.
- **Same for hive and kiln.** hived names the target; the mod only matches its own session id, or its organiser flag (title ends `: Organiser`, or its folder is the main checkout, or `/hive-band on`). Nothing is specific to one project.
- Rejected: the dashboard calling the desktop app (it can't: it's a web page with no handle on sessions); a hook-only route (above); the organiser polling `GET …/events` on a timer (costs a turn every few minutes and still lags).

### Who each action is for
| Action (event, by `you`) | Delivered to | The message says |
|---|---|---|
| Approve merge (`merge.approved`) | the organiser | approved, with the note; merge it now with `/hive:organise merge T4`, don't ask again |
| Send back / manual-check No (`task.stage` to `building`) | the task's session | sent back, with the reason; fix it, pass the gate, move it on as `/hive:build` says |
| Any other move by you (`task.stage`), e.g. a plan approved | the task's session if claimed, else the organiser | moved from → to, with the reason |
| Tick or untick (`task.tick`) | the task's session | which item; when every manual check is ticked, move it to `review` |
| Answer (`question.answered`) | the session that asked (its `question.open`), else the task's session, else the organiser | the question and the answer; carry on with it |
| Release (`task.release`) | the session that held the claim | the claim is gone; stop work on it |

"The task's session" is the session of the task's latest `task.claim` before the action. With no session recorded (a claim made without hived's MCP session), the action goes to the organiser instead. If that session has ended and the task has since been claimed by another session, the new holder gets it (except a release, which was about the old claim). The move a release makes is not delivered on its own: the release says it all. Only the last tick on a task says "every manual check is ticked".

### What hived adds
- Event kind `action.delivered` `{event: <action id>}`, with the taking session in `session` (migration `0005`). Events before the migration are never pending (a floor recorded by the migration), so a database upgrade doesn't replay old approvals.
- `GET /api/projects/{p}/deliveries`: the pending actions, oldest first, each `{event, kind, task, question?, to: {session?, organiser}, text, since, gone}`. `gone` is true when the target session's last lifecycle event is `session.end`; the card then says it waits for that session to come back. An action on a task that's `done`, or an approval a later send-back undid, is no longer pending.
- `POST /api/projects/{p}/deliveries/{event}` `{session}` with the token: records `action.delivered`. `404` when the event isn't a pending action, `409` when it was already taken or is for another session.
- `POST /api/projects/{p}/deliveries/{event}/return` `{session}` with the token: the session that took it couldn't hand it in (the engine refused the prompt), so it gives it back (`action.delivered {event, returned: true}`) and it's pending again. The mod does this by itself.
- **Only hived's own routes speak for the person.** `POST /events` has no token (hooks use it), so an event posted there, or imported from `.hive/events.jsonl`, that says `agent: you` or is an `action.delivered` gets `data.unverified: true`: it stays in the log but is never an action or a delivery. (`?demo` posts such events; they show in the log and reach no session.)
- Which session is the organiser is the mod's call (title, folder, `/hive-band on`); hived accepts any session's take of an organiser action. Forcing `/hive-band on` in a second session makes it eligible too; the first to take an action wins.

### On the card
While an action waits, its task's card (dashboard and panel) shows one line: `waiting for T4's session to pick this up`, `waiting for the organiser session`, or `T4's session has ended: this waits until it's back`. Once taken, the line goes, and the event log shows `action.delivered`.

### For later actions (T13 `start.requested`)
A new action is one more row in the table: hived's `delivery_target` maps the kind to the organiser, `delivery_text` writes its message ("The person asked to start T5: run `/hive:organise start T5`"), and its migration adds the kind next to `action.delivered`. The mod and the cards need no change.
