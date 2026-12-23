# Desktop app research (R0)

[← v2 plan](../v2-plan.md)

How much of hive can live inside the Claude desktop app through its mod system, and the plan for **W3**. Checked 2026-12-20 on Claude Code 2.1.353.

## Contents
- [What mods can do](mod-capabilities.md): surfaces, data, sessions, limits; each answer marked proven or from docs
- [W3 brief](w3-brief.md): files and done-when items
- [Probe mod](probe/register.tsx) and its [SSE test server](probe/sse-server.py): the throwaway prototype behind the "proven" answers

## Headline answers
1. **Surfaces:** pane beside the chat, band above the prompt, status line, toasts, OS notifications, ask dialogs, slash commands, right-click menu rows, content under tool-call rows. Panes and bands take **buttons, text inputs and selects** and redraw live when the mod's state changes. No HTML: the dashboard can't be embedded, and `http://` links draw as plain text.
2. **Data:** a mod **can** call hived (`$.http.fetch`, any method and headers, so the token header works), **can** follow its SSE stream live (`$.http.stream`, cut at ≤10 min / 4 MiB, so reconnect with `?after=`), **can** read `~/.hive/token`, and knows the session's id, root folder and cwd. Not its title (only through the app's session tools).
3. **Sessions:** a mod can **submit a prompt into its own session** (a button press counts as the person's turn) and **message another session**. It has no session-list API of its own, but `$.mcp.call` reaches any MCP server connected to the session, and in the app that includes the app's own session tools: **proven**, a mod listed the linked sessions with title, branch and state. Start, archive and title tools are reachable the same way (not called). So the organiser's view (children and their state) can live in the app; the acting (start, merge, archive) should stay with the organiser session's model, triggered by buttons.
4. **Limits:** 10 s per hook (streams run detached), 4 MiB per read/response/state, API tied to the CLI build and regenerated each update: re-validate after app updates.

Proven: fetch to hived, live SSE streaming, local file read (token-like file), session id/root/cwd, timers, status line, commands, and (loaded in the app) `$.mcp.call` listing sessions through the app's own tools. From docs only: buttons/inputs as the app draws them, bands, toasts, notifications, `prompt.submit`, `session.send`, session writes (start, archive).

## What is not proven yet
The probe loaded in this app session and proved the reads above. Not yet seen: the pane actually drawn on the desktop surface with working buttons and inputs. At `session.start`, `$.session.surfaces()` was empty and no render was recorded in the first 10 s, so the probe now logs surfaces and renders over time. W3's first step (10 minutes): load a tiny pane with a `Button` and an `Input` (`onSubmit` is required) in an app session, press and type, and confirm both reach the mod before building the band and actions on them.

## Can a mod open a new session? (T26)
Checked 2026-12-22 on Claude Code 2.1.354, from the mod API types (`claude-code.d.ts`), the `plugin-authoring` skill's `reference.md` and the description of the app's `start_session` tool. Nothing was opened to find out.

**Answer: the call exists and takes everything a child needs, but the docs don't say whether the app accepts it when the person pressed nothing in the app. That needs one live try.**

| Question | Answer | Where it comes from |
|---|---|---|
| Is there a mod method that opens a session? | No. `$.session` has none, and `$.agent.spawn` starts subagents. The Agent tool's `isolation: "remote"` opens "a separate session of the app", but "availability is gated", and it takes no branch to start from | API types |
| Can a mod call the app's `start_session`? | Documented as possible: `$.mcp.call("ccd_session", "start_session", {…})`. "No permission prompt: the plugin's call, seen by the hooks above it, is the grant." But "a host may withhold" a tool from the session. Seen listed as reachable in R0, never called | `mcp.call` in the API types; [mod capabilities](mod-capabilities.md#3-sessions) |
| Folder | `cwd`, but the app refuses it when it names the folder the organiser already runs in (seen in T34). Leave it out there: the session opens in this project | tool description; [lessons](../lessons.md) |
| Worktree | `use_worktree: true`, `source_branch`, `branch_name` | tool description |
| Title and prompt | `title` ("under 60 chars", so `{Project} : T<n> <Title>` may need cutting) and `prompt`; `background` of at least 80 characters is required too | tool description |
| Under the organiser, and its report back? | Yes for a session the organiser's model starts: it's linked and a note arrives when it ends a turn. Not known for one a mod starts | tool description |
| Does a dashboard start count as the person asking? | **Not to the app.** A turn a mod begins counts as the person's only with `consent`, "in answer to the person's press, typed command or `$.ui.ask` answer" on the mod's own elements in the app. A request that arrives over hived's stream is none of these, and "any other call runs as without `consent`" | `PromptSubmitArgs.consent` in the API types; `reference.md` |

**What is open:** the app refuses `start_session` on a turn an event began ([organiser](../components/organiser.md#when-it-stops)). Whether it holds a mod's own call to that rule isn't written anywhere. If it does, the panel can't open the session from a dashboard request, and the fallback is a session card to click (`initiation: "own_initiative"`). If the app refuses, that is the answer: the panel mustn't look for another way in.

**Decided (Q8, 2026-12-22):** a dashboard start waits for one press on `Start` in the panel. Claude Code counts the turn that press submits with `consent` as the person's, and the organiser's model opens the session in it as it always has ([panel](../components/panel-mod.md)). `$.command.run`, which `Start ready` used before, takes no `consent`. The live try wasn't needed; it stays here for anyone who wants starts with no press.

**Not proven yet:** that the app itself goes by the same rule. T26's manual check is the first real press. How the app has answered this project's organiser so far:

| Answer | Words |
|---|---|
| Opened | `Started session "…" (session_id: local_…, name: …). It runs on its own; you get a note here when its turn ends.` |
| Refused, a turn an event or another session began | "Start sessions only on the user's own words to you here; this turn runs an automated event, another session's message, or the task another session gave you." |
| Refused, over Remote Control | "The user is working over Remote Control, and this turn didn't begin with a message from them" |

Refusals come marked as errors. `consent` counts only "at the person's own machine", so expect a press from a phone to be refused.

**The live try:** in a scratch project, a mod submits a prompt nobody asked for, waits for that turn to end, then makes the call once with `initiation: "user_asked"` and no `cwd`. That is the order a dashboard start would follow. It settles whether the session opens, whether it is linked to its starter, and the refusal's words if not.

## Recommended design
Everything you **act on** moves into the app; the browser dashboard keeps what you **study or configure**.

```
┌ hive · kiln ─────────────────────────────── live ● ┐
│ kiln · 1 building · 3 review · 2 need you · 4 ready│
│╭ Needs you ───────────────────────────────────────╮│
││ T4 diskmap  ready to merge        [Approve] [Back]││
││ T6 picker   manual: hotkey opens picker   [Tick] ││
││ Q3 Use NSStatusItem or SwiftUI MenuBarExtra?     ││
││ [ type an answer…                       ] [Answer]││
│╰──────────────────────────────────────────────────╯│
│ Building · 1      Review · 3          Ready · 4     │
│ T3 procmon        T2 app shell        T7 prefs      │
│ Developer·Senior  Reviewer·Lead       T8 export     │
│ wt/t3 · 12m       2 findings · 4m     …             │
│                                                     │
│ [Merge next] [Start ready (2)]   Dashboard ↗        │  ← organiser only
└─────────────────────────────────────────────────────┘
 ▸ band: hive · 2 need you · T4 ready to merge [Approve] [Open]
 ▸ status: kiln · 1 building · 2 need you · 4 ready
```

| Piece | In the app | Why |
|---|---|---|
| **Board pane** (`/hive-board`) | Live from hived's stream; cards with role · level, owner, time in stage; press a card for its done-when list and timeline | The thing you look at all day, beside the chat |
| **Needs-you actions** | Tick, Answer, Approve, Send back, Release, through W1's routes with the token | v2's goal: act without leaving the app |
| **Band** | One row when something needs you, organiser session only | Seen without opening the pane; children stay quiet |
| **Toast / notification** | Toast on a new needs-you item; OS notification only if you've left | Pulls you back exactly when needed |
| **Status line** | As today, from hived | Cheap glance in every session |
| **Organiser buttons** | `Merge next`, `Start ready` submit `/hive:merge` / `/hive:organise start …` into the organiser session | The model keeps doing the work (worktrees, briefs, merges); the app just triggers it |
| **Commands** | `/hive-approve`, `/hive-answer`, `/hive-tick`, `/hive-dashboard` | Keyboard path, no model turn |
| **Browser dashboard keeps** | Settings and presets (W2), projects overview, flow metrics, full event log, anything for someone outside the app | Form-heavy or analysis views; mods can't host HTML |

Next after W3 (the read is proven): a **Children** section in the organiser's pane listing child sessions (title, state, waiting on you) with an `Open` button (`open_session_in`).

## Risks
| Risk | Mitigation |
|---|---|
| Mod API changes with app updates (it's versioned per CLI build) | Tests + `validate` in the W3 done-when; re-run after updates; keep to common elements |
| App session tools via `$.mcp.call` are undocumented for mods and may be withheld later | Design doesn't depend on them: buttons submit prompts instead; the children list is an add-on |
| Write actions from many sessions (every kiln session has the pane) | Routes are idempotent-ish with `409`s; buttons disable in flight; band and organiser buttons only in the organiser |
| Token in a mod's memory; mods run with your full powers | Local only; the token never leaves `127.0.0.1`; `validate` lists the hosts the mod calls |
| hived down or restarting | Offline view from `board.md`, auto-reconnect |
| kiln is live while W3 is tested | Test actions against a throwaway project (`HIVE_DB`/`HIVE_PORT`), read-only against kiln |

## Needs elsewhere (not changed here)
- **W1:** nothing new. Optional: SSE `: ping` comment every 15 s.
- **Organiser docs:** `docs/components/panel-mod.md` "Later" and `docs/components/dashboard.md` ("open it in the panel mod") are superseded by this design; W3 updates `panel-mod.md`, the organiser updates `dashboard.md` and `v2-plan.md`'s W3 row to point at [the brief](w3-brief.md).
