# v2 plan: run it from the app

[← plan](../PLAN.md) · [roadmap](roadmap.md)

**Built (by 2026-12-20). Kept as history; for how hive works now see [architecture](architecture.md) and [the organiser](components/organiser.md).**

**Goal:** you can run a whole parallel build without leaving the Claude desktop app: see it, answer it, approve it, tune it. v2 also takes in the two milestones that were skipped: the organiser (v0.6) and roles (v0.7).

**Done when:** a kiln milestone runs with one organiser session starting and merging children, tasks carrying roles, and you acting only through the dashboard or the app (answers, manual checks, merge approvals, settings).

## Contract (fixed here; sessions build to it)

### Safety for write routes
- **Host check on every route:** only `127.0.0.1:<port>` and `localhost:<port>` are served; anything else gets `421`. This blocks DNS-rebinding pages.
- **Token:** on first start hived writes a random 32-byte hex token to `~/.hive/token` (mode 0600). Every new write route needs header `X-Hive-Token`. The dashboard page gets it in `<meta name="hive-token">` when `/` is served (other sites can't read a cross-origin response). Local tools read the file. `POST /events` stays as it is (hooks), apart from the host check.

### New routes
All bodies JSON. Errors `{"error": "<message>"}`: `400` bad input or bad move, `401` missing or wrong token, `404` unknown project, task or question, `409` conflict (already claimed, already answered, settings changed since read). Actions are recorded with agent `you` and no session.

| Route | Does |
|---|---|
| `POST /api/projects/{p}/tasks/{id}/move` `{to, reason?}` | `move_task` |
| `POST /api/projects/{p}/tasks/{id}/tick` `{item, done?}` | `tick` |
| `POST /api/projects/{p}/tasks/{id}/release` | `release_task` |
| `POST /api/projects/{p}/tasks/{id}/approve` `{note?}` | Approves a merge. Task must be in `needs-you`; sends `merge.approved {note?}`. `TaskView.approved` is true while the task stays in `needs-you` after an approval |
| `POST /api/projects/{p}/questions/{id}/answer` `{text}` | `answer` |
| `GET /api/projects/{p}/events?after=&task=&kind=&limit=` | Events, oldest first, default limit 200, max 1000 (for the task timeline and `/hive:retro`) |
| `GET /api/projects/{p}/settings` | `{toml, values, etag}`: the main checkout's `hive.toml`, and its values by key (`"checks.on_stop"`) |
| `PUT /api/projects/{p}/settings` `{values, etag}` | Sets those keys in `hive.toml`, keeping comments, order and unknown keys; one `key = "value"` per line ([config](config.md)). `409` if the file changed since `etag`. Sends `settings.changed {keys}` |
| `GET /api/presets` | `[{name, title, summary, toml}]` from `templates/presets/` |

### New events
`merge.approved` `{note?}` (hived, with task) and `settings.changed` `{keys}` (hived): migration `0003` (W1). Listed in [events](events.md).

### Roles on tasks (v0.7)
- Board field `role:` (optional): one of `product`, `architect`, `designer`, `developer`, `tester`, `reviewer`, `analyst`, `writer` ([roles](roles.md)). `Task.role: Option<Role>`, shown in `TaskView` and on the dashboard. Migration `0004` adds `tasks.role` (W6).
- Agents: new `agents/product.md`, `designer.md`, `analyst.md`, `writer.md`. Existing names stay: `planner` is the Architect, `implementer` the Developer.
- Settings keys (from [settings](settings.md)): `[roles] enabled` (comma list) and `[roles] <role> = "lead" | "senior" | "junior"`; `[workflow] needs_you` (`every-merge` · `failures` · `manual-checks`), `approve_plans` (`yes`/`no`), `design_review` (`ui-tasks`/`no`); `[organiser] max_children` (number), `archive_after_merge` (`yes`/`no`).

### Organiser (v0.6)
- `/hive:organise` as in [organiser](components/organiser.md), on hived: children claim through the tools, the organiser merges with `/hive:merge`, respects `max_children`, names sessions `{Project} : T<n> <Title>`.
- `/hive:merge [T<n>]`: merges approved tasks (or, with `needs_you` not `every-merge`, clean ones) in order: serial-file tasks first, one at a time, rebase, merge, `on_stop` on main, `move_task done`. A conflict or a red gate goes back to `building`.
- `/hive:retro`: reads events (the route above, or `.hive/events.jsonl`), writes a short retro: gate failures, review findings, time in `needs-you`, friction questions; proposes lessons.

## Tasks
| Id | Session | Builds | Files (only these) |
|---|---|---|---|
| R0 | Desktop app research | What a desktop-app mod can do for hive, and a plan for W3 | `docs/research/**` (new), scratch folders |
| W1 | hived actions | Host check, token, write routes, events route, settings read/write, presets, migration 0003 | `hived/src/http.rs`, new `hived/src/settings.rs`, new `hived/src/store/actions.rs`, `store/mod.rs`, `store/state.rs`, `event.rs`, `db.rs`, `migrations/0003_*`, `hived/tests/http_*`, `hived/tests/settings_*` |
| W2 | Dashboard | Buttons on needs-you items and cards (tick, answer, approve, send back, release), settings screen with presets, role on cards | `hived/assets/**` |
| W3 | App integration | Built from [R0's brief](research/w3-brief.md): hive-panel 0.2 with the live board pane, needs-you actions, organiser band and buttons, toasts, status line, commands | `mod/hive-panel/**`, `docs/components/panel-mod.md` |
| W4 | Merge and retro | `/hive:merge`, `/hive:retro` | `skills/merge/**`, `skills/retro/**` |
| W5 | Organiser | `/hive:organise`, child-brief form in `/hive:handover`, organiser doc | `skills/organise/**`, `skills/handover/**`, `docs/components/organiser.md`, `docs/components/handover.md` |
| W6 | Roles | `role:` on the board and in hived, four new agents, `/hive:build` and `/hive:plan` picking agents by role and level from `[roles]` | `agents/**`, `hived/src/board.rs`, `hived/src/model.rs`, `migrations/0004_*`, `skills/build/**`, `skills/plan/**`, `hived/tests/roles_*`, `docs/roles.md` |

R0, W1, W2, W4, W5 and W6 run in parallel; W3 starts after R0. Shared files: `store/mod.rs` and `db.rs` are W1's (W6 asks for the one line its migration needs); `model.rs` is W6's (W1 asks for `TaskView.approved` if it lives there). Nobody edits `Cargo.toml`/`Cargo.lock` without asking. The organiser owns the other docs and merges W1, W6, then the rest.

**Live system:** kiln runs on hived throughout. Tests use `HIVE_DB`, `HIVE_PORT` and temp folders; never `~/.hive`, port 7473 or the kiln folder; no `cargo build --release` or `cargo install`.

## Status
R0, W1, W2, W4, W5 and W6 are merged on `main` (135 tests). Fixed at merge: migrations ordered `0003` then `0004`; the token side file is unique per call (a race W1's own test caught); `demo.js` is served; `/hive:review` always hands clean tasks to `needs-you` (merge) so `/hive:merge` never misses one; `/hive:build` without hived reports instead of editing the board in a worktree. Desktop-app research: [desktop-app](research/desktop-app.md). W3 is merged too: in the app, button presses and live updates were seen working; Enter in a text box never reached the mod, so each input has a send button. kiln has hive-panel 0.2 installed.

Open at the time, from the sessions: `TaskView` had no needs-you reason (it has `needs_you_reason` now); `approve_plans` wasn't enforced; nothing real had run with roles, `/hive:organise` or `/hive:merge` (hive has since built itself with all three).
