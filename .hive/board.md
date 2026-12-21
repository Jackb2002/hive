# Board: hive

hive building itself. The organiser is the main `Organiser` session; children run one task each in their own worktree. Follow-ups come from v1–v2 session reports and from kiln, hive's first user.

## Rules
- **kiln runs on hive live.** Never touch `~/.hive` (database, token), port 7473 or anything under `/Users/jackpersonal/Projects/hive-kiln/kiln` except to read. Tests use `HIVE_DB`, `HIVE_PORT` and temp folders. Scratch projects with a `hive.toml` must set `HIVE_PORT` to a spare port, or their hooks post events to the live hived.
- **Never `cargo build --release` or `cargo install`:** the release binary is the one kiln's sessions run. The organiser rebuilds and rolls it out after each merge, trying migrations on a copy of the live database first.
- A change to hived's database adds a numbered migration in `hived/migrations/`; never edit an old one. Events of a new kind need one too.
- Only the organiser edits `PLAN.md`, `docs/roadmap.md` and the `docs/v*-plan.md` files; a task reports what they need.
- Mod changes (`mod/hive-panel/**`) must pass `claude plugin test mod/hive-panel` and `claude plugin validate mod/hive-panel` (the CLI is at `~/Library/Application Support/Claude/claude-code/<version>/<id>/claude.app/Contents/MacOS/claude`).
- Only `hived/Cargo.toml` and `hived/Cargo.lock` are serial files; a task that needs a new crate stops at `needs-you`.

## T1: Give TaskView the reason a task needs you
- status: done
- depends: none
- owner: none
- files: hived/src/tools.rs, hived/src/store/**, hived/src/mcp/**, hived/tests/store_needs_you*.rs
- spec: docs/v2-plan.md#status
- done-when:
  - [x] `TaskView` has `needs_you_reason: Option<NeedsYouReason>`, set from the move that put the task in `needs-you` and cleared when it leaves
  - [x] `list_tasks` and `GET /api/projects/{p}` return it; existing clients still parse (`#[serde(default)]`)
  - [x] A test moves a task to `needs-you` with each reason and back out, and checks the field each time

## T2: Notice a dead live stream sooner
- status: done
- depends: none
- owner: none
- files: hived/src/http.rs, hived/tests/http_stream*.rs
- spec: docs/research/desktop-app.md#needs-elsewhere-not-changed-here
- done-when:
  - [x] The stream sends a `: ping` comment every 5 s when there are no events
  - [x] A test reads a quiet stream and sees a ping within 6 s

## T3: Enforce approve_plans
- status: done
- depends: none
- owner: none
- role: architect
- files: skills/plan/**, skills/organise/**
- spec: docs/settings.md
- done-when:
  - [x] With `[workflow] approve_plans = "yes"`, `/hive:plan` writes new tasks as `spec`, and they move to `planned` only after the person approves the plan in chat or on the dashboard
  - [x] `/hive:organise` lists unapproved plans in the needs-you queue
  - [x] With `approve_plans` unset or `"no"`, nothing changes
  - [x] `docs/settings.md` no longer says nothing enforces it (reported to the organiser, who edits it)

## T4: Keep scratch projects out of the live hived
- status: done
- depends: none
- owner: none
- files: scripts/**, hooks/**
- spec: docs/events.md#where-events-go
- done-when:
  - [x] Hooks send events to hived only for a project whose root is not under the system temp folder or a scratchpad, unless `HIVE_PORT` is set explicitly; otherwise they write `.hive/events.jsonl` only
  - [x] A test (bash) runs the hook in a temp project without `HIVE_PORT` against a listening dummy port and sees no request
  - [ ] Manual check: a scratch project's events no longer appear in the live dashboard's projects list

## T5: Learn from kiln's first milestone
- status: done
- depends: none
- owner: none
- role: analyst
- files: docs/lessons.md, docs/retros/**
- spec: skills/retro/SKILL.md
- done-when:
  - [x] `/hive:retro` runs on kiln's events (read only, from the live hived's events route) and its output is saved as `docs/retros/kiln-m2.md`
  - [x] Its 3–5 proposed lessons are added to `docs/lessons.md` after the person agrees to each
  - [x] Each lesson that implies a change to hive is listed in the report as a proposed task

## T6: Fill in the plugin's metadata
- status: done
- depends: none
- owner: none
- role: writer
- files: README.md, .claude-plugin/plugin.json, mod/hive-panel/.claude-plugin/plugin.json, docs/install.md
- spec: docs/install.md
- done-when:
  - [x] `claude plugin validate .` and `claude plugin validate mod/hive-panel` show no author or README warnings
  - [x] README has the marketplace install lines for both plugins and links to `docs/install.md`

## T7: Make every needs-you prompt answerable on the spot
- status: done
- depends: none
- owner: none
- files: skills/**, agents/**, docs/components/handover.md, docs/components/organiser.md, hived/assets/dashboard.js, mod/hive-panel/hooks/**
- spec: docs/components/dashboard.md
- done-when:
  - [x] A written rule (in `docs/components/organiser.md` and every skill or agent that calls `ask` or moves a task to `needs-you`): one decision per prompt; the options are in the prompt itself, one line each; never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer
  - [x] `ask` callers pass the short options in `context` and the dashboard and panel show them as buttons, with a free-text answer still possible
  - [x] Manual checks are written as numbered steps with what you should see, shown in full on the card
  - [x] After Approve merge, the card shows "Approved: the organiser merges it next" and hides Send back
  - [x] Fix the dashboard bug seen five times on 2026-12-20 (T1, T2, T3, T4, T6): each Approve merge was followed 1–4 s later by a Send back with reason "approved", and the approval's note was empty. A test reproduces it first (approve with a typed note, then check no move was sent)

## T8: hived skips scratch projects too
- status: done
- depends: none
- owner: none
- files: hived/src/main.rs, hived/src/mcp/project.rs, hived/tests/scratch_*.rs
- spec: docs/events.md#where-events-go
- done-when:
  - [x] `hived --mcp` in a project under the system temp folder or a `scratchpad` path, with `HIVE_DB` unset, doesn't register it in `~/.hive/hive.db` or import its events (same rule as `hive_is_scratch` in `scripts/events.sh`)
  - [x] A test runs the check against temp and non-temp paths, and one starts hived in a temp project with `HIVE_DB` pointing at a test file and sees no project row
  - [x] Manual check: start a session in a scratch project; it doesn't appear on the live dashboard

## T9: List plans waiting for approval in the needs-you queue
- status: done
- depends: none
- owner: none
- files: hived/src/store/state.rs, hived/src/model.rs, hived/tests/store_plan_approval.rs, hived/tests/board_spec_stage.rs
- spec: docs/settings.md
- done-when:
  - [x] With `approve_plans = "yes"`, hived's needs-you list has one `decision` item per `spec` task ("plan to approve"), so the dashboard and panel show it
  - [x] T3's saved tests (`t3-store_plan_approval.rs`, `t3-board_spec_stage.rs` in the shared notes folder) are added and pass

## T10: Reconnect when the live stream goes quiet
- status: done
- depends: none
- owner: none
- role: designer
- files: hived/assets/dashboard.js, mod/hive-panel/hooks/live.ts, mod/hive-panel/tests/**
- spec: docs/research/desktop-app.md
- done-when:
  - [x] The dashboard and the panel drop the stream and reconnect (with `after=`) after 15 s with no event or ping
  - [x] A panel test feeds a stream that stops and sees a reconnect; the dashboard part is a manual check
  - [x] While reconnecting, both show "reconnecting…" instead of stale data

## T11: Fix the hook edge cases T4's tests found
- status: done
- depends: none
- owner: none
- files: scripts/**, hooks/**
- spec: docs/components/hooks.md
- done-when:
  - [x] `bash scripts/test-scratch-events-edge.sh` passes all 70 checks, or a failing check is shown to expect the wrong thing and is corrected (F1 and F3 expect exit 0 from a failing gate, which should block with 2)
  - [x] Hooks never write into `.hive` when it's a file, read-only, or full; they exit 0 and lose the event quietly

## T12: Start children in the project's own folder; give the writer a shell
- status: done
- depends: none
- owner: none
- role: architect
- files: skills/organise/**, skills/handover/**, agents/writer.md, docs/components/handover.md
- spec: docs/components/organiser.md
- done-when:
  - [x] `/hive:organise start` passes the project root as the session's folder, so the worktree is cut from the project's repo even when the organiser runs elsewhere
  - [x] Every child brief starts with a check that `git rev-parse --git-common-dir` is the project's and stops if not
  - [x] The writer agent can run the commands its task's done-when names (Bash), still never changing behaviour

## T13: Drag cards between columns on the dashboard
- status: needs-you
- depends: T7, T10
- owner: claude/t13-drag-cards-eccba8
- role: designer
- files: hived/assets/dashboard.js, hived/assets/dashboard.css, hived/assets/demo.js, hived/src/**, hived/migrations/**, hived/tests/**, mod/hive-panel/**, skills/organise/**, docs/components/dashboard.md, docs/events.md
- spec: docs/components/dashboard.md
- done-when:
  - [x] A card can be dragged to another column; while dragging, only the columns hived allows (`Stage::can_move_to`) light up, and the rest are dimmed and refuse the drop
  - [x] A drop asks one short question before sending (for example "Send T3 back to building? What needs fixing?"), then posts the existing move route; hived's refusal text shows on the card if it says no
  - [x] Dropping on Done is refused with "Merges go through the organiser"; approving stays a button
  - [x] Dragging a ready Planned card to Building asks "Start T3 now?" and, on yes, asks the organiser to start it: hived records a `start.requested` event (new kind, with its migration), the organiser's `/hive:organise` and the panel's band list it, and in the desktop app the panel runs `/hive:organise start T3` in the organiser session. The card shows "starting…" until the child claims it. A task that isn't ready (dependencies not done, or files overlapping a running task) refuses the drop and says why
  - [x] Works with the keyboard too (pick up, arrow to a column, Enter), and on `?demo`
  - [x] Manual check: drag a needs-you card to Building on `?demo` and see it move, then try Done and see it refused

## T14: A pause switch that stops every build and test
- status: done
- depends: none
- owner: none
- files: scripts/**, hooks/**, hived/src/**, hived/migrations/**, hived/tests/**, hived/assets/dashboard.js, mod/hive-panel/**, skills/pause/**, skills/resume/**, skills/build/**, skills/organise/**, docs/components/hooks.md
- spec: docs/components/hooks.md
- done-when:
  - [x] A paused state per project (a Pause / Resume button on the dashboard and in the panel, and `/hive:pause`, `/hive:resume`) that the Stop and SubagentStop gates honour: while paused they skip `on_stop` and let the session stop
  - [x] While paused, `/hive:organise` starts nothing and `/hive:build` refuses to start, each saying why
  - [x] A test pauses a scratch project and sees the gate skip with exit 0

## T15: Questions about a spec task don't strand its plan
- status: done
- depends: none
- owner: none
- files: hived/src/store/tools_impl.rs, hived/tests/store_plan_approval_edges.rs
- spec: docs/stages.md
- done-when:
  - [x] `ask()` with a `task` in `spec` records the question but leaves the task in `spec`, so it can still move to `planned`
  - [x] The two `#[ignore]`d tests in `hived/tests/store_plan_approval_edges.rs` are un-ignored and pass
  - [x] `roundup`'s `next_step` puts tasks ready to start ahead of plans waiting for approval

## T16: Scratch sessions get a clear "scratch project" error
- status: done
- depends: none
- owner: none
- files: hived/src/mcp/mod.rs, hived/src/tools.rs, hived/src/main.rs, hived/src/http.rs, hived/tests/scratch_error*.rs, hived/tests/scratch_edges.rs
- spec: docs/events.md
- done-when:
  - [x] In a scratch project on the live database, hive's tools say "this is a scratch project, so hive is off; set HIVE_DB to use a test database", not "no hive.toml"
  - [x] A test checks the message

## T17: Dashboard actions reach the session they're for
- status: done
- depends: none
- owner: none
- role: architect
- files: hived/src/**, hived/migrations/**, hived/assets/dashboard.js, mod/hive-panel/**, skills/organise/**, skills/build/**, docs/components/**
- spec: docs/components/dashboard.md
- done-when:
  - [x] Approve merge on the dashboard or panel tells the organiser session at once, and it merges without being asked again in chat
  - [x] Send back, a manual-check tick or No, and an answer to a question reach the task's own session, which picks them up without the person saying anything there
  - [x] Works for both hive and kiln organisers; a session that's gone shows the action as waiting on the card rather than losing it
  - [x] A test does each action against a scratch hived and sees it delivered once

## T18: Dashboard card polish
- status: done
- depends: T17
- owner: none
- role: designer
- files: hived/assets/dashboard.js, hived/assets/*.css
- spec: docs/components/dashboard.md
- done-when:
  - [x] A merge card doesn't repeat the bare word "merge" under its title; a question card doesn't show the question twice; a ticked manual check doesn't show its text twice
  - [x] Cards don't redraw while the person is mid-click or typing (seen: buttons moved and went stale between clicks during the T7 check)

## T19: Hand the dashboard port over to a newer hived
- status: planned
- depends: none
- owner: none
- role: architect
- files: hived/src/main.rs, hived/src/http.rs, hived/src/upgrade.rs, hived/src/lib.rs, hived/tests/upgrade*.rs, hived/assets/dashboard.js, docs/components/hived.md, docs/hived-contract.md, docs/install.md
- spec: docs/components/hived.md
- done-when:
  - [ ] A newer hived that finds the port held by an older one asks it to hand over (a token-guarded route); the older one stops serving HTTP and keeps its MCP session, so the newest build always serves the dashboard, never an older one that grabs the port back
  - [ ] `hived upgrade` tries pending migrations on a copy of the database first, refuses with the error if they fail, then takes over the port
  - [ ] The dashboard footer shows the serving build (version and git commit) and its start time
  - [ ] Tests run two hived on a scratch port and see the newer one end up serving, and a failing migration leave the old one in place

## T20: One gate test run at a time across sessions
- status: planned
- depends: none
- owner: none
- files: scripts/gate.sh, scripts/lib.sh, scripts/test-gate-queue*.sh, hived/src/**, hived/migrations/**, hived/tests/gate_queue*.rs, hived/assets/dashboard.js, mod/hive-panel/**, docs/components/hooks.md, docs/config.md, docs/events.md
- spec: docs/components/hooks.md
- done-when:
  - [ ] The Stop and SubagentStop gates take a slot before running `on_stop` and give it back after; `[checks] max_parallel` in `hive.toml` sets the slots across every project on the machine (1 if unset)
  - [ ] A gate waiting for a slot says so ("gate queued, 2nd in line") and the dashboard and panel show it on the task's card
  - [ ] A slot whose session died is freed (by process id or a timeout), so one crash never blocks every gate
  - [ ] Pause still skips the gate without taking a slot
  - [ ] A test runs three gates at once on a scratch project with one slot and sees them run one after another

## T21: Conveyor mode for the organiser
- status: planned
- depends: T19, T20
- owner: none
- role: architect
- files: skills/organise/**, skills/merge/**, docs/components/organiser.md, docs/settings.md, docs/config.md, templates/**
- spec: docs/components/organiser.md
- done-when:
  - [ ] `[organiser] conveyor = "on"` makes the organiser run without asking: start ready tasks up to `max_children` (files and serial rules as now), merge each task that reaches needs-you for `merge` when `needs_you` doesn't ask for merges, run the checks on main, roll out hived with `hived upgrade`, archive the child, start the next
  - [ ] It stops and asks only for a manual check, a failing gate or check on main, a question, or a refused claim; Pause stops it starting or merging anything
  - [ ] Each step it takes is one line in the chat, and the dashboard shows "conveyor on"
  - [ ] Manual check: with conveyor on and two small ready tasks, both start, merge and archive with no question asked

## T22: Children can ask for more files
- status: planned
- depends: none
- owner: none
- role: architect
- files: hived/src/**, hived/migrations/**, hived/tests/widen_files*.rs, hived/assets/dashboard.js, mod/hive-panel/**, skills/build/**, skills/organise/**, docs/hived-contract.md, docs/components/hived.md, docs/events.md
- spec: docs/hived-contract.md
- done-when:
  - [ ] A new MCP tool `widen_files(id, globs, why)` adds globs to a claimed task's `files`; hived grants it at once when no other building, verifying or review task's files overlap, and records `task.files` with the reason
  - [ ] An overlapping request is refused with the overlapping task and files, and goes to the organiser as a question instead
  - [ ] Granted globs show in `.hive/board.md` and on the card; `/hive:build` uses the tool instead of stopping when it needs a file outside `files`
  - [ ] Tests cover a grant, an overlap refusal and a request on an unclaimed task

## T23: Replay a run on the dashboard
- status: planned
- depends: none
- owner: none
- role: designer
- files: hived/assets/**, hived/src/http.rs, hived/tests/http_timeline*.rs, docs/components/dashboard.md
- spec: docs/components/dashboard.md
- done-when:
  - [ ] A Timeline view per project: one lane per task, coloured by stage over time, from the event log
  - [ ] Gate runs show as dots (green pass, red fail), review findings as marks, and time waiting on you shaded; hovering one shows its event
  - [ ] A time range picker (last day, last run since a date) and a play button that replays the events at speed
  - [ ] Works on `?demo`, and stays responsive with 2,000 events
  - [ ] Manual check: open the Timeline for hive and see T10 to T18 as lanes with their gate runs
