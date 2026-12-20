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
- status: building
- depends: none
- owner: claude/t1-needs-you-reason-567ec5
- files: hived/src/tools.rs, hived/src/store/**, hived/src/mcp/**, hived/tests/store_needs_you*.rs
- spec: docs/v2-plan.md#status
- done-when:
  - [x] `TaskView` has `needs_you_reason: Option<NeedsYouReason>`, set from the move that put the task in `needs-you` and cleared when it leaves
  - [x] `list_tasks` and `GET /api/projects/{p}` return it; existing clients still parse (`#[serde(default)]`)
  - [x] A test moves a task to `needs-you` with each reason and back out, and checks the field each time

## T2: Notice a dead live stream sooner
- status: building
- depends: none
- owner: claude/t2-stream-ping-a91c1c
- files: hived/src/http.rs, hived/tests/http_stream*.rs
- spec: docs/research/desktop-app.md#needs-elsewhere-not-changed-here
- done-when:
  - [x] The stream sends a `: ping` comment every 5 s when there are no events
  - [x] A test reads a quiet stream and sees a ping within 6 s

## T3: Enforce approve_plans
- status: building
- depends: none
- owner: claude/t3-approve-plans-1bfaa9
- role: architect
- files: skills/plan/**, skills/organise/**
- spec: docs/settings.md
- done-when:
  - [x] With `[workflow] approve_plans = "yes"`, `/hive:plan` writes new tasks as `spec`, and they move to `planned` only after the person approves the plan in chat or on the dashboard
  - [x] `/hive:organise` lists unapproved plans in the needs-you queue
  - [x] With `approve_plans` unset or `"no"`, nothing changes
  - [x] `docs/settings.md` no longer says nothing enforces it (reported to the organiser, who edits it)

## T4: Keep scratch projects out of the live hived
- status: building
- depends: none
- owner: claude/t4-scratch-isolation-dc83ef
- files: scripts/**, hooks/**
- spec: docs/events.md#where-events-go
- done-when:
  - [x] Hooks send events to hived only for a project whose root is not under the system temp folder or a scratchpad, unless `HIVE_PORT` is set explicitly; otherwise they write `.hive/events.jsonl` only
  - [x] A test (bash) runs the hook in a temp project without `HIVE_PORT` against a listening dummy port and sees no request
  - [ ] Manual check: a scratch project's events no longer appear in the live dashboard's projects list

## T5: Learn from kiln's first milestone
- status: needs-you
- depends: none
- owner: claude/t5-kiln-retro-4e01a0
- role: analyst
- files: docs/lessons.md, docs/retros/**
- spec: skills/retro/SKILL.md
- done-when:
  - [x] `/hive:retro` runs on kiln's events (read only, from the live hived's events route) and its output is saved as `docs/retros/kiln-m2.md`
  - [ ] Its 3–5 proposed lessons are added to `docs/lessons.md` after the person agrees to each
  - [x] Each lesson that implies a change to hive is listed in the report as a proposed task

## T6: Fill in the plugin's metadata
- status: building
- depends: none
- owner: claude/t6-plugin-metadata-23dd70
- role: writer
- files: README.md, .claude-plugin/plugin.json, mod/hive-panel/.claude-plugin/plugin.json, docs/install.md
- spec: docs/install.md
- done-when:
  - [x] `claude plugin validate .` and `claude plugin validate mod/hive-panel` show no author or README warnings
  - [x] README has the marketplace install lines for both plugins and links to `docs/install.md`

## T7: Make every needs-you prompt answerable on the spot
- status: planned
- depends: none
- owner: none
- role: product
- files: skills/**, agents/**, docs/components/handover.md, docs/components/organiser.md, hived/assets/dashboard.js, mod/hive-panel/hooks/**
- spec: docs/components/dashboard.md
- done-when:
  - [ ] A written rule (in `docs/components/organiser.md` and every skill or agent that calls `ask` or moves a task to `needs-you`): one decision per prompt; the options are in the prompt itself, one line each; never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer
  - [ ] `ask` callers pass the short options in `context` and the dashboard and panel show them as buttons, with a free-text answer still possible
  - [ ] Manual checks are written as numbered steps with what you should see, shown in full on the card
  - [ ] After Approve merge, the card shows "Approved: the organiser merges it next" and hides Send back
