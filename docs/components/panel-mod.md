# Panel mod

[← plan](../../PLAN.md)

A panel inside the Claude desktop app, beside the chat, showing the hive board for the project the session is in. Source: [`mod/hive-panel/`](../../mod/hive-panel/), built with the `plugin-authoring` skill.

## v2 (built): hive's control surface, live from hived
Everything you act on is in the app; the [dashboard](dashboard.md) keeps settings, the projects overview, metrics and the full event log. Design and reasons: [desktop app research](../research/desktop-app.md).

- **Pane** `hive` (`/hive-board`): the status line and `live ●`; a **Needs you** box with actions; one column per stage (route order, `done` as a count). Cards show id and title, role · level (role from the board, `Developer` when unset; level from the claim), owner branch and time in stage. Pressing a card opens its **detail**: done-when checklist (Tick on open manual items), claim with `Release`, and its timeline from `GET /events?task=`; `Back` returns.
- **Needs-you actions**, each through W1's routes with `X-Hive-Token`: manual check → one `Tick` per open item; question → `Input` + `Answer`; merge → `Approve` (the input's text as an optional note) and `Send back` (the input's text as the reason, `move {to: building}`); any claimed task (detail) → `Release`. A button shows `…` while its request is in flight and ignores presses; the route's own error text (`400/401/404/409`) shows under the item. Inputs keep what you type as you type (`onInput`), so the button sends it; Enter in an answer box sends too.
- **Band** above the prompt: `hive · 3 need you · T4 ready to merge [Approve T4] [Open]`, nothing otherwise. **Organiser session only**: its title ends `: Organiser` (read through the app's own session tools), or its folder is the project's main checkout. `/hive-band on|off|auto` overrides that for a session.
- **Toasts and notifications** (organiser only, so children aren't nagged): a needs-you item not seen before raises a toast once and an OS notification that fires only if you've left the session (`untilBack`, keyed by item). Items already there when the session starts are recorded, not raised.
- **Organiser buttons** (organiser only): `Merge T4` (the approved merge first, else the first merge item; `Merge next` when none) runs `/hive:merge T4`, and `Start ready (n)` runs `/hive:organise start T5 T6` in the session, as if typed: the model does the work; the mod never starts, merges or archives anything itself. With nothing to merge or start they read `Nothing to merge` / `Nothing ready` and do nothing. A line under them says what happened: sent, or that the skill isn't available because the hive plugin is off in that session. `Dashboard ↗` opens hived in the browser.
- **Actions reach their session (T17)**: on each snapshot refresh the mod also reads `GET …/deliveries`, takes the ones meant for this session (its session id, or the organiser's when this is the organiser session) with `POST …/deliveries/{event}`, and submits each one's text into the session with `$.prompt.submit`, which starts a turn once the session is idle. hived refuses a second take, so each action is handed in once. While one waits, its card (and the task detail) shows `waiting for T4's session to pick this up`, or that the session has ended. Design: [dashboard.md](dashboard.md#actions-reach-the-session-theyre-for). File: `hooks/deliver.ts`; test: `deliver.test.tsx`.
- **Status line**: `kiln · 1 building · 3 need you · 2 ready` from hived; `kiln · offline` (or nothing) when hived is down.
- **Commands** (answered by the mod, no model turn): `/hive-board`, `/hive-approve T4 [note]`, `/hive-answer Q3 <text>`, `/hive-tick T4 2`, `/hive-dashboard` (opens `http://127.0.0.1:<port>` with `open`: the app draws only `https` links), `/hive-connect <port> [token file|-] [project] | default`, `/hive-band on|off|auto`.

### How it gets its data
- **Project:** the hived project whose `root` is the longest prefix of the session's folder; else the main checkout of its git repository (`git rev-parse --git-common-dir`, for a worktree outside the main folder). `/hive-connect … <project>` pins one by name.
- **Live loop** (one per session, started at `session.start`, detached): `GET /api/projects/{p}`, then `GET …/stream?after=<last event id>` for up to 10 min (the mod's stream limit). Each event other than `tool.use` refetches the snapshot, so a stage change made by any session shows within about a second. When the stream ends it reconnects with `after=`; when it fails, it polls the snapshot every 3 s and retries the stream with backoff (1 s doubling to 30 s).
- **Offline:** when hived doesn't answer, the pane says `hived not running` and how to start it (a session with the hive plugin starts it, or run `hived`), with no board: the board lives only in hived ([skills](skills.md#hive-needs-hived)), so there's no offline board view and no file fallback. When hived has no project for the folder it says `hived has no project for this folder`; while the stream reconnects, `reconnecting…`. It recovers by itself when hived answers.
- **Port and token:** port from `/hive-connect`, else `HIVE_PORT`, else 7473. Token from the file `/hive-connect` names, else `token` next to `$HIVE_DB` when set, else `~/.hive/token`; read on the first write and again after a `401`, once.
- **The surface:** the desktop app attaches to a session only when it's shown, so the pane opens on `session.attach` as well as at start (where `$.session.surfaces()` is often still empty).

### Files
`mod/hive-panel/hooks/`: `register.tsx` (hooks and commands only), `api.ts` (hived client), `live.ts` (loop, SSE parsing, toasts, status line), `project.ts` (which project), `actions.ts` (actions, detail view), `views.tsx` (pane trees, band text), `values.ts` (initial state). Tests: `pure.test.ts`, `live.test.tsx` (a fake hived answering `http.fetch`), `offline.test.tsx` (hived down, no project, reconnecting). Check with `claude plugin validate mod/hive-panel` and `claude plugin test mod/hive-panel`, and again after each app update (the mod API is tied to the Claude Code build).

### Turning it on
`claude plugin install hive-panel@hive-local --scope local` from the project folder (see [install](../install.md#panel)), or `/reload-plugins` in a session where v0 is installed. It needs hived with W1's routes (the token file exists once that hived has started). The pane opens by itself where there's a board; `/hive-board` opens it.

## What a mod can do (checked 2026-12-20)
Panes, a status line, toasts, bands above the prompt and slash commands; read files (`$.fs`), run commands and timers (`$.clock.every`); keep state across reloads (`$.state`). A mod could read a board file without a server, but since T24 the board lives only in hived.

## Later
- A **Children** section in the organiser's pane: child sessions with title, state and whether they wait on you, read through the app's session tools (proven in R0), with an `Open` button.
- hived: an SSE `: ping` comment more often than the default 15 s would let the mod notice a dead stream sooner (works without it).
