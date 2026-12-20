# W3 brief: hive in the desktop app

[← desktop app research](desktop-app.md)

**Task:** W3 (app integration) of [v2](../v2-plan.md). Turn `mod/hive-panel` from a read-only file viewer into the app's hive control surface, on hived. Design: [desktop-app.md](desktop-app.md#recommended-design). What mods can do: [mod-capabilities.md](mod-capabilities.md).

**Starts after:** W1 merged (token, host check, write routes, events route). Uses W6's `role` on `TaskView` if merged; shows nothing for it otherwise.

**Build with** the `plugin-authoring` skill. Check with `claude plugin validate mod/hive-panel`, `tsc -p mod/hive-panel`, `claude plugin test mod/hive-panel`.

## Files (only these)
| File | Holds |
|---|---|
| `mod/hive-panel/hooks/register.tsx` | Hooks only: `session.start`, commands, `ui.render` for Pane and AbovePrompt; logic lives in the files below |
| `mod/hive-panel/hooks/api.ts` (new) | hived client: base URL from `HIVE_PORT` (default 7473), token from `~/.hive/token` (re-read on `401`), `getProjects`, `getProject`, `getEvents`, `move`, `tick`, `release`, `approve`, `answer`; maps `{error}` + status to a short message |
| `mod/hive-panel/hooks/live.ts` (new) | One detached loop per session: `GET /api/projects/{p}` snapshot, then `$.http.stream(/stream?after=<id>, {timeoutMs: 600000})`, parse `id:`/`data:` lines, apply to the snapshot atom, reconnect with backoff (1 s → 30 s); falls back to polling the snapshot every 3 s and to `board.ts` (files) when hived is down |
| `mod/hive-panel/hooks/project.ts` (new) | Which hived project this session is in: longest `root` prefix of `$.session.root()`; else the main checkout from `git rev-parse --git-common-dir` |
| `mod/hive-panel/hooks/views.tsx` (new) | Pane trees: needs-you box, board columns, task detail, offline view |
| `mod/hive-panel/hooks/board.ts` | Kept as the offline fallback (unchanged parser) |
| `mod/hive-panel/hooks/*.test.tsx` | Tests (below), hived mocked with a `http.fetch` hook |
| `mod/hive-panel/types/index.d.ts` | New atoms (`live`, `view`, `pending`), new `shape` tags |
| `mod/hive-panel/.claude-plugin/plugin.json` | Version `0.2.0`, description |
| `docs/components/panel-mod.md` | v2 section replacing "Later"; organiser merges it |
| `docs/install.md` (Panel section only) | Reload note, hived and token requirement |

Don't touch `hived/**`, `skills/**`, other docs. Needs from others: nothing beyond W1's contract. Optional ask to W1/organiser: a `: ping` SSE comment every 15 s so a dead stream is noticed sooner (the mod works without it).

## Done when
1. **Live from hived:** in a kiln session the pane shows hived's board (every worktree's tasks as one), cards with role · level, owner branch and time in stage; a stage change made by any session shows within 2 s with no polling while the stream is up.
2. **Offline:** with hived stopped, the pane says "hived not running", shows the `board.md` view read-only, and recovers by itself when hived returns.
3. **Needs you box with actions** (each calls the W1 route with `X-Hive-Token`, disables while in flight, shows the route's error text on `400/401/404/409`):
   - manual check: one `Tick` button per open item;
   - question: `Input` + `Answer`;
   - merge: `Approve` (optional note) and `Send back` (`Input` reason → `move {to:"building"}`);
   - any claimed task (detail view): `Release`.
4. **Task detail:** pressing a card shows its done-when checklist, owner, role/level and its timeline from `GET /events?task=`; `Back` returns to the board.
5. **Band:** when the project has needs-you items, a row above the prompt: `hive · 2 need you · T4 ready to merge [Approve] [Open]`; none otherwise. Shown only in the organiser session (title ends `: Organiser`, or session root is the main checkout), so children aren't nagged.
6. **Toasts and notifications:** a new needs-you item raises a toast once; if you've left the session, an OS notification (`$.ui.notify` with `untilBack`, keyed by item so it isn't repeated).
7. **Status line:** `kiln · 2 building · 1 needs you · 3 ready` from hived (falls back to files).
8. **Organiser buttons** (organiser session only): `Merge next` submits `/hive:merge` and `Start ready` submits `/hive:organise start …` into the session with `$.prompt.submit` from the press (the model does the work; the mod never starts or archives sessions itself).
9. **Commands:** `/hive-board` (open), `/hive-approve T4 [note]`, `/hive-answer Q3 <text>`, `/hive-tick T4 2`, `/hive-dashboard` (opens `http://127.0.0.1:7473` with `open`). Each answers with the route's result, no model turn.
10. **Tests** cover: project matching (worktree inside and outside the main folder), SSE parsing across chunk boundaries, reconnect with `after=`, each action's request (method, path, body, token header), `401` re-reads the token, offline fallback, band only in the organiser.
11. **Checked in the app** on a live kiln board: actions only on a test project or with the person's OK (kiln is live), screenshots of pane and band in the report.
