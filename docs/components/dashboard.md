# Live dashboard

[← plan](../../PLAN.md)

A live control room for each project, served by [hived](hived.md). Open it in the desktop app's browser pane or a normal browser. Inside the app, the [panel mod](panel-mod.md) covers ticking, answering, approving merges, sending back, releasing and pausing; plan approval, board editing, drag, settings, the projects overview and the event log are only here.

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
| **Board** | One column per [stage](../stages.md) (Backlog, Spec, Needs you and Blocked only when they hold a task); cards show task, agent, level, branch, time in stage. **New task** and **Rules** buttons are on the board |
| **Needs you** | Pinned at the top; see below |
| **Agents** | Each agent with level, model, current task, and how long it's been working |
| **Task detail** | A drawer with the task's facts, actions, done-when checklist, gate runs, review findings, timeline and [records](#records-t49) |
| **Records** | Search [task records](handover.md#task-records): every project (`#/records`) or one (`#/p/<project>/records`, the **Records** tab) |
| **Event log** | Recent and live events, filterable by task, agent or kind |
| **Settings** | The project's `hive.toml` values and presets (`#/p/<project>/settings`) |

A **Pause** button turns the project's checks off or on. The footer shows the build of the hived that serves the page.

## Timeline (T23)
`#/p/<project>/timeline` (the **Timeline** tab): one lane per task over time, built in the page from the event log (`GET /api/projects/{p}/events`, paged 1,000 at a time, then the live stream). The code is `hived/assets/timeline.js`; its range, axis, lane and clustering functions touch no page, and `hived/tests/http_timeline.rs` runs them with node where it's installed. A task's drawer opens over it (`…/timeline/t/<id>`).

| Part | Shows |
|---|---|
| **Range** | Last 24 h (default), Last run (everything after the latest hour or more with no events), or Since a date |
| **Axis** | An hour or more with no events collapses to a dashed break ("9h quiet"); breaks narrow so they never take over a third |
| **Lanes** | A task with an event in the range, or in a stage other than done or backlog during it, in order of first activity. **No task** is first: gate runs and findings that name no task (hover for the branch); the page never guesses one |
| **Bars** | The stage, in the board's colours; `done` is a thin line; very short stages in a row become one mark that lists them |
| **Waiting on you** | The `needs-you` stage, hatched over the whole lane |
| **Marks** | Gate runs (green dot, red diamond) on top, review findings (triangle, by worst of high, medium, low; critical, and any other word the task drawer shows as bad, counts as high; the rest as low) below; close ones share a mark with a count |

Hover or focus shows the event; a click or Enter pins it and offers **Open T12**; Escape closes it. Each lane is one Tab stop: arrows move along and between lanes. **Play** replays the range in 60, 30 or 10 seconds with a playhead, shading what hasn't happened yet; events arriving meanwhile are counted, and drawn on **Stop** or at the end. `?demo&events=2000` serves a generated log.

## Records (T49)
The task's drawer has a **Records** section: its [task records](handover.md#task-records), newest first, each with its kind, version, role, level, time, and badges when text was cut or removed. Click one for its whole text. Filter by kind or search by words. **Delete records** asks first, naming the task and how many, and then deletes them all for good. A task that is no longer on the board keeps the section, under **No such task in this project**.

The search page takes words, a task id and a kind, and lists matches with an extract and a link to the task. It says when nothing is found or the search fails.

Stored text is only ever shown as text: no HTML, markdown or links. The page sends the token to read records. The code is `hived/assets/records.js` and `records.css`; live updates don't redraw what you are typing or reading there.

## Needs you
Everything waiting for a person, oldest first. The reason is one of these:
| Reason | Example |
|---|---|
| `manual-check` | Click through a menu or hotkey the tests can't reach, then tick it |
| `answer` | An agent or `/hive:ask` raised a question |
| `permission` | Claude is waiting on an approval prompt |
| `decision` | A plan waiting for your approval (with `approve_plans = "yes"`), or a task moved here with another reason |
| `gate-exhausted` | Tests still failing after the retry limit |
| `merge` | A reviewed branch is ready to merge |

Everything else should flow without you. Time spent in this lane is the main measure of how well hive runs.

A card holds all it shows: long options, words and links wrap inside it. Where there's room for two columns, a card with an answer box takes two.

## Built with
Plain HTML and a small script served by hived; live updates from `/api/projects/{p}/stream`. No build step, so agents can change it easily.

## Actions (v2)
On needs-you items, cards and the task panel: tick a manual check, answer a question, approve a merge (with a note), send a task back to building, release a claim. On `spec` cards, approve a plan (when `approve_plans` is `yes`). Each sends the token from the page ([v2 contract](../v2-plan.md#safety-for-write-routes)); errors show hived's own text. A settings screen (`#/p/<project>/settings`) edits `hive.toml` with presets ([Autonomous](../settings.md#autonomous-and-its-safeguards) says what will run unasked and warns when no check is set). `?demo` fakes the write routes in the page for trying the UI without a real project.

## Editing the board (T24)
The board lives only in hived, so the dashboard is where a person changes it by hand (a session can too, through the [tools](skills.md#hive-needs-hived)). Each form sends the token, shows hived's own error text, and leaves stages, claims and ticks alone.
- **New task:** title, spec link, files (one glob a line), done-when (one item a line; `Manual check:` for manual ones), depends, role, risk (see [conveyor and risk](#conveyor-and-risk)), and stage (`backlog`, `spec` or `planned`, default `planned`). `POST /api/projects/{p}/tasks`; hived gives out the id and the new card appears from the stream (`task.added`).
- **Edit task:** the same fields, filled in, from the task panel. Sends only what changed with `PATCH /api/projects/{p}/tasks/{id}` (`task.edited`); a done-when item whose text is unchanged keeps its tick. **Remove** (`DELETE /api/projects/{p}/tasks/{id}`, after one confirm) is offered only for an unclaimed task in `backlog`, `spec`, `planned`, `blocked` or `done` that nothing depends on; hived's `409` says why otherwise.
- **Rules:** the board's intro and rules (one rule a line), read with `GET /api/projects/{p}/rules` and saved with `PUT /api/projects/{p}/rules` (`rules.changed`).

## Conveyor and risk
[Conveyor mode](organiser.md#conveyor-mode) is off by default. With it off, the page shows a risk level only where a task has one. The rules are in [conveyor mode](organiser.md#conveyor-mode) and [conveyor, risk and decisions](../hived-contract.md#conveyor-risk-and-decisions); this section says what you see.
- **Header:** with conveyor on, a badge `conveyor on · <autonomy>` (`careful`, `balanced` or `hands-off`), and `, paused` while paused.
- **Cards:** a risk badge: `low risk`, `medium risk`, `high risk`, `always asks`, or `not rated yet` (conveyor on, and hive hasn't rated the task). The reason shows on hover. Done tasks have no badge.
- **Task drawer:** a Risk row with the level, the reason, and who set it (you or hive). A task that always asks has **Let hive decide again**, which gives the rating back to hive. A card the setting stops says why in one line.
- **New task and Edit task:** a **Risk** field: Hive decides (Not set when conveyor is off), Low, Medium or High. A level you set is a floor: hive may raise it, never go below it. With conveyor on, a title alone in New task (no done-when items, no stage picked) starts in Backlog, and hive works out the rest.
- **Needs you:** your items come first. Items the organiser handles first are under **With the organiser first**.
- **Decided by organiser:** the latest calls the organiser made with `decide`, five at a time (**show all** for more), each with its reason and **Send back**. Sending one back sets the task to high risk and makes it always ask until you set or clear its risk.
- **Settings:** the settings screen has **Conveyor**, **How much runs unasked** (the `autonomy` choices) and **Push after merge**.

`hived export` leaves risk out of the board Markdown ([board format](../board-format.md)).

## Drag between columns (T13)
Drag a card to another column instead of hunting for its button. It is only a faster way to the actions that already exist: nothing moves without one short question, and hived stays the judge of what's allowed.

### Which columns light up
The dashboard holds a copy of `Stage::can_move_to` (same table as [hived-contract](../hived-contract.md#stage-moves); a test in the dashboard's script check compares the two). While a card is held, each column is one of:
| State | When | Look | On drop |
|---|---|---|---|
| **Lit** | `from.can_move_to(col)` and not Done | accent border and tint (`--accent`), label "Drop to move" in the header | opens the question |
| **Refuses** | Done, only when the card is in `review` or `needs-you` (so `can_move_to` says yes but merges aren't done here) | lit dashed, with the lock text "Merges go through the organiser" in the column | nothing is sent; the message stays on the card (see below) |
| **Dimmed** | everything else, including the card's own column | 40% opacity, `cursor: not-allowed` | nothing; the card snaps back, one-line message "T3 can't go from building to planned" under the card |

Per source:
| From | Lit | Question (below) |
|---|---|---|
| backlog | spec | move |
| spec | planned | move |
| planned | building | start |
| building | verifying, planned | move / release |
| verifying | review, building, needs-you | move / send back / move |
| review | building, needs-you, done* | send back / move / refused |
| needs-you | building, review, done* | send back / move / refused |
| done | none (every column dimmed) | |
| any but done | blocked (if the board shows a Blocked column) | block |
| blocked | none yet (the snapshot has no `blocked_from` and there is no unblock action on the page; the card isn't draggable) | |

\* Done always shows as Refuses, never as Lit, even though hived would take `review → done` when the project asks for no merges: approving stays the "Approve" button. A drop on Done never sends anything.

### The question
One inline strip under the card, in the target column, reusing the action form used by "Send back" (`formAction`: same busy key pattern `drag:T3`, same `act-msg` line, same Enter to send and Escape to cancel). Text is the question; one decision; nothing is sent until Yes.
| From → to | Question | Reason box | Buttons | Sends |
|---|---|---|---|---|
| any back to `building` (verifying, review, needs-you) | "Send T3 back to building? What needs fixing?" | yes, required (an empty one says so and sends nothing) | **Send back** / Cancel | `POST …/tasks/T3/move {to:"building", reason}` |
| backlog → spec, spec → planned | "Move T3 to Spec?" / "Move T3 to Planned?" | no | **Move** / Cancel | move `{to}` |
| building → verifying | "Move T3 to verifying? The gate normally does this." | optional ("why?") | **Move** / Cancel | move `{to, reason}` |
| verifying → review, verifying/review → needs-you | "Move T3 to Review?" / "Move T3 to Needs you? Why does it need a person?" | needs-you: required | **Move** / Cancel | move |
| building → planned | "Release T3? Its session is told to stop; the work stays on its branch." | no | **Release** / Cancel | `POST …/release` (existing) |
| any → blocked | "Block T3? What is it waiting on?" | required | **Block** / Cancel | move `{to:"blocked", reason}` |
| planned → building | "Start T3 now?" (see next) | no | **Start** / Cancel | move `{to:"building"}` |

- **Yes:** button says "Sending…" (busy); on success a `✓` line ("T3 moved to Review") and the card slides to its new column with the next refresh. **Cancel / Escape:** the strip closes and the card is exactly where it was; nothing is sent.
- **hived says no** (409/400, or `can't move…`): its own text shows in red (`act-msg bad`, `role="alert"`) on the card, the strip stays open so the person can edit the reason or cancel. The card never moves on its own. The error stays until the next action on that card.
- **Done refusal:** the drop shows "Merges go through the organiser." as a red message on the card for 12 s, with no strip. A card waiting for its merge approval adds "Approve the merge on the card.", where the Approve button is.

### Planned → Building is "start", not a move
A claim needs a branch and a session, so the dashboard can't move the task itself.
**Chosen:** the dashboard posts the *same* move route (`to:"building"`) for a planned card. For that one pair hived's `act_move` does not append `task.stage`; it checks the task is startable and records **`start.requested`** `{task}` (agent `you`, by token) and answers `200 {requested:true}`. Why this over a new route: one route for every drop, so the page has no start-specific code path beyond the label; and the readiness rules (dependencies done, `files` free of running tasks, project not paused) live only in hived, which already knows them (`next_ready`, `NotReady`, `FilesOverlap`), so the page can't disagree with it. The card's `ready` flag is only a hint. Rejected: a `POST …/start` route (a second path to keep in step) and posting `task.claim` from the page (no branch, no session).

hived's checks, in order, each a refusal whose text the card shows:
| Check | Text |
|---|---|
| project paused (`paused` on GET /api/projects/{p}) | "Paused by <by> since <time>: nothing starts until it's resumed." (`Paused` has `since`, `by`; no free-text reason) |
| a dependency isn't done | "T3 can't start: waiting for T1, T2." (ids of the undone ones) |
| files overlap a task in building/verifying/review (only with the default `overlap = "refuse"`) | "T3 can't start: it changes files T5 is using (src/app.rs)." |
| touches serial files (either overlap setting) | "T3 can't start: it touches serial files (Cargo.lock), and so does T5. They run one at a time." |
| already requested and not yet claimed | "Already asked to start T3." |
| otherwise | recorded |

With `overlap = "rebase"`, a card whose `files` overlap a task at work shows an `overlaps T5` badge instead of a refusal. Serial files are refused under either setting. See [overlapping tasks](organiser.md#overlapping-tasks).

- Hived's refusals are 409 `Conflict` (400 for a move it doesn't allow). Built in `hived/src/store/actions.rs` (`start_as_you`), answered `200 {requested:true, task}`.
- **Before dropping** the page also helps with what it already has: if `!t.ready` the question text is replaced by the refusal ("Start T3? It isn't ready yet: waiting for T1") and **Start** is off; while `S.state.paused` the Building column is **Refuses** with the paused text. The page never tries to compute overlaps; it relies on hived's text on the drop.
- **Question when ready:** "Start T3 now?" — **Start** records the request; in the desktop app the person then presses `Start T3` once in the organiser session's hive panel ([below](#how-the-organiser-gets-it-t17)). Cancel leaves it.
- **After Yes:** the card shows a chip `starting…` (pulsing dot) and stays in Planned; its drag handle is off. hived says so in the snapshot: `start_requested` (when) on the task, set from the database (not the recent events) while the latest of its `start.requested` (from you, never a hook's), `task.stage`, `task.claim` and `task.release` is that request. A claim, a release, any stage change (a board edit counts) or a newer ask clears it, so a task that leaves planned and comes back is asked afresh.
- **If it never clears** (in the app, most often because nobody has pressed Start in the panel yet; the chip doesn't say so): after 2 minutes the chip text becomes `still waiting for the organiser session` (using the T17 delivery line when `deliveries` has it), the card becomes draggable again and the person may ask again (hived refuses a second ask before the 2 minutes with "Already asked to start T3."). No "Withdraw" (YAGNI).

### How the organiser gets it (T17)
`start.requested` is one more T17 pending action, no new delivery route: `delivery_target` → the organiser; `delivery_text` → "The person asked to start T3: run `/hive:organise start T3`." hived's migration `0007` adds `start.requested` next to `action.delivered`, [events](../events.md) lists it, and `/hive:organise` lists pending requests (in a terminal it starts them; in the app it says where to press). In the desktop app the panel mod in the organiser session doesn't submit it: it shows `Start T3` on its band and card, and the person's one press there submits the prompt (T26, [panel](panel-mod.md)), because the app opens a session only when the person asked in the app. A request that `start_requested` no longer shows (see above) is no longer pending. A `start.requested` posted over `POST /events` is always marked `data.unverified`, whoever it names.
**Panel band** (mod/hive-panel), one line while one is pending: `▶ T3 start requested`, with a `Start T3` button. Several: `▶ start requested: T3, T5`. It goes with the claim.

### Keyboard
Cards are focusable (`tabindex=0`, `role="button"`, `aria-roledescription="draggable card"`, `aria-describedby` on a hint: "Press Space to pick up").
| Key | Does |
|---|---|
| Space or Enter on a card | pick up: columns light and dim as for a mouse drag; focus stays on the card; the card is held (`aria-grabbed`-style state class) |
| ← / → | move the target column across **all** columns, landing on refused ones too (so the person hears why rather than the cursor skipping); dimmed columns are announced "not allowed" and Enter on them does nothing |
| Enter or Space | drop on the current target: opens the question, focus goes to its first field (reason box, else the main button) |
| Escape | while held: put it down, nothing sent; in the question: Cancel. Focus returns to the card |
| Tab | puts the card down (cancel) and moves on |
Announcements in one visually hidden `aria-live="polite"` region: "Picked up T3. Columns you can drop it on: Verifying, Planned.", "Building. Allowed." / "Done. Not allowed: merges go through the organiser.", "Dropped T3 on Building. Question: Send T3 back to building?", "Cancelled. T3 stays in Review.", and the result text of the action (success, or hived's refusal, `role="alert"`).

### Look and motion
- The held card dims in place (placeholder keeps its height); a ghost follows the pointer (a copy at 90% opacity, `--shadow-lift`, tilt 1°), id and title on one line, clamped to 28 characters with an ellipsis (full title in the `title` attribute); in a narrow column it keeps its width.
- Hover on a lit column: stronger tint and a 2px accent outline; hover on Refuses: the lock text turns visible. Dimmed columns never highlight.
- Dropping on empty columns is allowed: the placeholder text "Drop here" shows in them while dragging.
- `prefers-reduced-motion`: no ghost tilt, no pulse, no slide; the card simply appears in its column. The `starting…` dot is static.
- Use `--accent`, `--bg-lane`, `--danger`, existing `.badge` and `.act-msg` classes; no new colours.
- A needs-you lane card can be dragged too (it's the same card); dropping it on Building from the lane is the demo case.
- Touch: the same pointer events, long-press (300 ms) starts a drag; the buttons stay available everywhere.

### Busy, redraws and reconnects
- A held card and an open question count as busy (T18): `S.ui.busy["drag"]` is set from pick-up until the drop closes or is cancelled, and `S.dq` holds the question (until it has been left alone for 60 s), so `whenIdle` redraws wait and the board does not re-render under the pointer. Snapshots are still absorbed into state; they paint after the drag ends.
- If the stream drops mid-drag (T10 `reconnecting…`, `isStale()`): the drag is cancelled, the card returns, and the banner says "Lost the connection; nothing was sent." An open question closes too, with "Lost the connection; nothing was sent. Drop it again." on the card. If the card's stage changed meanwhile (another window moved it) the strip closes with "T3 moved to X while you were deciding; ask again."
- While sending, a reconnect doesn't cancel the request; the result line shows when it lands.

### Errors and edges
| Case | Shows |
|---|---|
| no token on the page | the same text the other actions show; drag still lights columns, and the drop shows the error line |
| hived unreachable / 5xx | "Can't reach hived: <text>", or hived's own text for a 5xx, in red; the strip stays open and Yes works again |
| long title | one line in ghost and question ("Send T3 back to building?" never includes the title) |
| long reason | a one-line box that scrolls sideways |
| empty column | "Drop here" placeholder while dragging |
| needs-you lane and board both hold the card | one drag state; the question opens in the target column, and Cancel puts focus back where the drag started |
| dropping on the card's own column | no-op, no message |

### `?demo`
Drag, the question and the keyboard all work on `?demo` (the same code; `demo.js` answers the routes).
| Request | Demo answers |
|---|---|
| move to an allowed stage | moves the task (`task.stage` event) as now |
| move `to:"done"` | 409 "Merges go through the organiser" |
| move planned → building, ready | records a `start.requested` event, answers `{requested:true}`; the card shows `starting…`; after 4 s the demo posts `task.claim` + `task.stage` (building) and the chip clears |
| move planned → building, not ready | 409 "T3 can't start: waiting for T1." (also overlap text when `files` overlap) |
| demo paused | 409 paused text |
| release | as now |
Demo events carry no token, so they reach no session (T17).

For the needs-you cards, kiln's demo has a short question (Q1), long options in both lists (Q91 under Needs you, Q92 under With the organiser first), a manual check (T5) and a merge (T2).

### Manual check (done-when 6)
1. Open the dashboard at `/?demo`. Drag a needs-you card (in the lane or its column) over the board: Building and Review light up; Planned, Spec and the rest dim; Done shows the lock text.
2. Drop it on Building. See "Send T… back to building? What needs fixing?". Type a reason, press **Send back**: the card is in Building.
3. Drag another card to Done: nothing moves, and "Merges go through the organiser" shows on the card.
4. Pick a card with Tab, Space, → to a column, Enter: the same question opens; Escape leaves the card where it was.

## Actions reach the session they're for (T17)
An action on the dashboard or in the panel is the person's word, given once. hived records it as an event; it then has to reach the session that acts on it, at once, without the person repeating it in that session's chat.

### Route chosen: hived keeps the ledger, the panel mod in each session pushes
- **hived** works out, for each action, which session it's for and keeps it **pending** until that session takes it. Taking it is one `POST`; a second take is refused (`409`), so an action is delivered once even when two sessions both qualify (two organiser windows). `GET /api/projects/{p}/deliveries` lists what's pending, with the words to deliver, so the dashboard and panel can show it on the card (they read it with each snapshot refresh).
- **The panel mod** ([panel-mod.md](panel-mod.md)) already runs inside every session in the desktop app and already follows the project's live stream. On each refresh it takes the pending actions meant for its own session (by session id, or "the organiser" when it's the organiser session) and submits each as a prompt into that session with `$.prompt.submit`: the engine queues it and starts a turn as soon as the session is idle. The model reads "The person approved T4's merge on the dashboard: merge it now with /hive:organise merge T4" and acts; nobody types anything there.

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
| Start request (`start.requested`) | the organiser | run `/hive:organise start T4` |
| Send back of a decision (`decision.returned`) | the organiser | the decision sent back, with the note |
| New task you add while conveyor is on (`task.added`), until hive has rated it | the organiser | the new task; work it out and rate it |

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
