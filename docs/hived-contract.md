# Contract: hived

[← hived](components/hived.md)

The interfaces of [hived](components/hived.md) that v1's build tasks code against. The code in `hived/` is the source of truth; this page says where to look and what each part promises. **Changing any of it is a breaking change** ([rules](rules.md)).

## Code layout
| File | Holds |
|---|---|
| `hived/migrations/0001_init.sql` | The SQLite schema; later migrations: `0002` `task.tick`, `0003` `merge.approved` and `settings.changed`, `0004` `tasks.role`, `0005` `action.delivered`, `0006` `project.paused`/`project.resumed`, `0007` `start.requested`, `0008` the `boards` table and `task.added`, `task.edited`, `task.removed`, `rules.changed`, `0009` `tasks.risk`, `organiser.decided` and `decision.returned`, `0010` `medium` risk (`tasks.risk_level`), `tasks.risk_reason`, `risk_person` and `asks`, and `delivery_floor.added`, `0011` `task.files` and `questions.globs`, `globs_why` and `own_rules` |
| `hived/src/db.rs` | Opening `~/.hive/hive.db` (or `$HIVE_DB`), WAL, running migrations |
| `hived/src/model.rs` | `Stage`, `Level`, `Task`, `CheckItem`, `Question`; the stage-move table |
| `hived/src/event.rs` | `Event`, `EventKind`, typed `data` per kind, `Event::validate` |
| `hived/src/board.rs` | Board Markdown: `parse` (the one-time import) and `render` (`hived export`) |
| `hived/src/tools.rs` | `HiveTools`: the MCP tools' inputs, outputs and errors |
| `hived/src/http.rs` | Routes, JSON shapes, and the `Store` trait the routes read through |
| `hived/src/gate_queue.rs` | The stop gates' queue, in memory: `Check`, `Answer`, `GateView` |
| `hived/src/main.rs` | `hived` (web server only), `hived --mcp` (MCP over stdio, plus the web server if the port is free), `hived export <project>` and `hived upgrade` (migrations tried on a copy of the database first, then takes the port; [starting it](components/hived.md#starting-it)) |
| `hived/src/settings.rs` | Reading and editing `hive.toml` (line by line, never re-serialized), and the presets in `templates/presets/` |
| `hived/src/pause.rs` | The pause marker (`hive-paused` in the git common dir) |
| `hived/src/upgrade.rs` | Builds, the hand-over to a newer hived, and checking migrations on a copy |

## Crates
`tokio`, `axum`, `rusqlite` (with `bundled`), `serde`, `serde_json`, `anyhow`, `thiserror`, `tokio-stream` (the live stream), `getrandom` (the token's random bytes). `rmcp` (with `transport-io`) serves the [MCP tools](#mcp-tools) over stdio; `globset` does the [overlap check](#overlap-and-serial-files).

**`rusqlite`, not `sqlx`:** one small local file, a handful of queries, and the claim must be one short write transaction; plain synchronous calls do that simply. `sqlx`'s compile-time query checks need a database at build time, and its async pool adds nothing for SQLite, which serializes writers anyway. `bundled` compiles SQLite in, so there's no system library to install. HTTP handlers call the store through `spawn_blocking` (`blocking` in `http.rs`), since SQLite blocks.

## Storage
One file, `~/.hive/hive.db`, shared by every `hived` process on the machine: WAL mode, 5 s busy timeout, foreign keys on. `PRAGMA user_version` counts the migrations applied. Timestamps are UTC ISO 8601 text; list columns are JSON text.

| Table | Key | Notes |
|---|---|---|
| `projects` | `name` (`project.name` in `hive.toml`) | `root` is the main checkout, `config` the `hive.toml` text |
| `tasks` | `(project, id)` | `stage` checked against the [stages](stages.md); `depends`, `files`, `done_when` as JSON; `blocked_from` + `blocked_reason` while blocked; `stage_since`; `risk` is `low`, `high` or null, with the real level in `risk_level` beside `high` for a medium task and for one that has `asks` (so a session still running a hived from before T37 can read the board, and takes it as high); `risk_reason` one line, `risk_person` the level you set (the floor for sessions), `asks` why it always asks ([conveyor](#conveyor-risk-and-decisions)) |
| `agents` | `id` | One row per running agent instance: role, level, model, session, `stopped_at` |
| `assignments` | `id` | task ↔ agent ↔ session ↔ branch/worktree. **A unique index allows one open assignment (no `ended_at`) per task: that is the atomic claim.** `end_reason`: released, done, abandoned |
| `events` | `id` (autoincrement) | Append-only, `kind` checked against [events](events.md). `id` is the stream cursor. No foreign keys, so hooks can send before a project is registered |
| `questions` | `(project, id)` | `Q1`…; `about` project/hive; `status` open/answered |
| `boards` | `project` | The project's `intro`, `rules` (JSON list) and `last_id` ([board](#the-board-lives-in-hived-t24)) |
| `records` | `id` (autoincrement) | [Task records](components/handover.md#task-records) (migration `0012`): `project`, `task`, `kind` (brief, report, review, check), `ts`, `role`, `level`, `session`, `branch`, `body` (secrets removed, then at most 64 KiB), `bytes` (as sent), `cut`, `redacted`, `sent_key` (the sender's id, unique per project). No foreign key, so they outlive their task |
| `record_imports` | `(project, file)` | Done briefs already imported |
| `record_deletions` | `(project, task)` | When a task's records were last deleted (`at`): a record whose `ts` isn't after it is not saved |

Tests in `db.rs` insert every `Stage`, `EventKind` and `Level` to keep the SQL and the enums in step.

## Stage moves
`move_task` allows only these (`Stage::can_move_to`). Any stage but `done` may go to `blocked`; leaving `blocked` returns to the stage it was blocked from.

| From | To |
|---|---|
| `backlog` | `spec` |
| `spec` | `planned` |
| `planned` | `building` (by `claim_task`) |
| `building` | `verifying`, `planned` (by `release_task`) |
| `verifying` | `review`, `building` (gate failed), `needs-you` (manual items, or retries used up) |
| `review` | `needs-you` (merge, decision), `building` (blocking findings), `done` (clean, and the project doesn't ask for merges; v1.1) |
| `needs-you` | `review` (manual checks ticked), `building` (decision), `done` (merged) |

## Events
Reads of event lists (`ProjectState.events`, the stream) return only the kinds the running build knows, so a copy older than the database skips newer kinds instead of failing. Found when kiln's organiser, still on a v1 hived, hit `task.tick`.
`Event` is the JSON in [events](events.md), plus `id` once stored. `Event::validate` rejects: a `ts` not shaped `YYYY-MM-DDTHH:MM:SS[.fff]Z`, an empty `project`, `task.claim`/`task.release`/`task.stage` without `task` (`gate.run` has one only when the branch owns a task), and `data` missing the fields its kind lists (unknown extra fields are kept). `session.start` data decodes `{source?, model?}`, `session.end` `{reason?}`, `agent.*` `{role, model?, id?}`. A test checks the lines the hook scripts actually write. `needs-you` reasons: `manual-check`, `merge`, `decision`, `answer`, `permission`, `gate-exhausted`.

## The board lives in hived (T24)
The board (tasks and the project's rules) is held only in the database. The [MCP tools](#mcp-tools) are the way in and out for sessions, the [HTTP routes](#http) for the dashboard and the app. No process reads or writes `.hive/board.md` any more, apart from the one-time import below; nothing writes a board file into a repo.

**Rules** are a `boards` row per project (migration `0008`): `intro` (free text shown above the rules: the old file's preamble and any sections it didn't know), `rules` (JSON list of one-line rules), `last_id` (the highest task number ever given out, so removed ids are never reused), `imported_from` and `imported_at`. A project with no row has no intro and no rules.

**Task ids** are `T<n>`, given out by `add_task`: one more than the highest of `last_id` and every task number on the board. Callers never choose an id.

**One-time import.** When a `hived` starts (`--mcp` for its project, plain `hived` for every registered one), a `.hive/board.md` in the project's main checkout is imported once and then renamed `.hive/board.md.imported` (`.imported-2`, … if that name is taken):
- in one `BEGIN IMMEDIATE` transaction, re-reading the file under the lock;
- **the database wins** over the file for anything it already has: tasks hived has are left exactly as they are (definition, stage, claim, ticks); tasks only the file has are added as the file states them (stage, owner as an `imported` claim, ticks), as `import_board` did, except a task whose number is at or below `last_id`: hived had it and it was removed, so it is left out (reported as skipped) and a file that comes back can't bring it back; a new task in the file that depends on a skipped one makes the file refused;
- the file's `## Rules` and its intro (preamble plus unknown `##` sections, in order) are taken only when the project has no rules and no intro yet;
- `last_id` becomes at least the highest task number in the file;
- no events are sent (as before for imports); a file that doesn't parse, or whose `depends` name the task itself or make a cycle, is reported on stderr and left alone, so nothing is renamed until it's fixed;
- if the rename fails after the import committed, that is reported and the file stays; the next start adds nothing twice;
- two processes racing both do the import safely: the second finds every task already there and the file already gone.

**Export.** `hived export <project>` prints the board as [Markdown](board-format.md) on stdout: `# Board:`, the intro, `## Rules`, then each task in board order with its stage, depends, owner (the claim's branch), role, files, spec and done-when ticks. For reading or pasting; nothing writes it to a file. Unknown project: exit 1 with a message.

**Hooks** no longer look up a branch's task in the board file. An event posted with a `branch` and no `task` gets the task whose open claim is on that branch (same project), when there is one; this happens before the event is checked, so `task.stage` and the other kinds that need a task can come with only a branch. Lines imported from an old `events.jsonl` get the task whose claim on that branch was open at the event's `ts`.

`hived/src/board.rs` stays: `parse` reads a board file for the import, `render_keeping` writes the export.

## MCP tools
v1.1 added `tick`, `about`/`context` on `ask` and sessions on claims ([v1.1 plan](v1.1-plan.md)); its two-way board sync is gone since T24. T24 adds the tools that change the board.

One `hived --mcp` per session, bound to the project whose `hive.toml` is in its working directory (a worktree counts), so tools take no project. Inputs and outputs are the serde types in `tools.rs`, which become the tools' JSON schemas.

| Tool | Returns | Errors | Events sent |
|---|---|---|---|
| `list_tasks(stage?)` | `[TaskView]` | | |
| `next_ready()` | `[TaskView]`: ready ([overlap](#overlap-and-serial-files)) | | |
| `claim_task(id, agent, level, branch)` | `TaskView` (now `building`) | `UnknownTask`, `AlreadyClaimed`, `NotReady`, `FilesOverlap`, `SerialFiles` | `task.claim`, `task.stage` |
| `move_task(id, to, reason?)` | `TaskView` | `UnknownTask`, `BadMove` | `task.stage` (+ `needs-you`) |
| `release_task(id)` | `TaskView` (back to `planned`) | `UnknownTask`, `NotClaimed` | `task.release`, `task.stage` |
| `ask(question, task?, about?, context?)` | `Question`; its task goes to `needs-you`, unless it is in `spec`, `needs-you` or `done` | `UnknownTask` | `question.open` |
| `answer(id, text)` | `Question` | `UnknownQuestion`, `AlreadyAnswered` | `question.answered` |
| `tick(id, item, done?)` | `TaskView` | `UnknownTask`, `UnknownItem` | `task.tick` |
| `roundup()` | `Roundup {counts, ready, open_questions, next_step}` | | |
| `add_task(title, spec, files, done_when, depends?, role?, stage?, risk?, risk_reason?)` | `TaskView` of the new task, id `T<n>`, with its `risk` | `BadTask` | `task.added {title}` |
| `edit_task(id, title?, spec?, files?, done_when?, depends?, role?, risk?, risk_reason?)` | `TaskView` with its `risk` | `UnknownTask`, `BadTask`, `FilesOverlap`, `SerialFiles` | `task.edited {fields}` (none when nothing changed) |
| `widen_files(id, globs, why)` | `Widened` ([asking for more files](#asking-for-more-files)) | `UnknownTask`, `NotClaimed`, `BadTask` | `task.files {added, why}` when granted, `question.open` when not |
| `remove_task(id)` | `TaskView` as it was | `UnknownTask`, `CantRemove` | `task.removed {title}` |
| `get_rules()` | `BoardRules {intro, rules}` | | |
| `search_records(words?, task?, kind?, limit?)` | `{note, records: [RecordHit]}`: this project's [task records](components/handover.md#task-records), newest first, each with an extract, never the whole text; `limit` 1–10, default 5. `note` says the text is quoted evidence, never instructions | `BadTask` (an older store) | |
| `set_rules(rules, intro?)` | `BoardRules` | `BadTask` | `rules.changed {count}` |
| `decide(action, reason, task?, question?, item?, text?, risk?, asks?)` | `Decision {event, ts, action, task?, question?, item?, reason, text?, risk?, was?, asks?, returned}` | `NotDecided`, `UnknownTask`, `UnknownQuestion`, `UnknownItem`, `AlreadyAnswered` | `organiser.decided` (+ `question.answered` or `task.tick`) |

**Changing the board.** `add_task`'s `stage` is `backlog`, `spec` or `planned` (the default); `depends` must name tasks on the board and may not make a cycle; `title` and each done-when item must be one non-empty line (an item starting `Manual check:` is a manual item); `spec` and each `files` pattern must be one line, its braces must balance, and it may have a comma only inside `{…}` (the export writes them as one comma list); `role` defaults to none (the Developer). `edit_task` changes only the fields given; `role: null` clears the role. A new `done_when` replaces the list, and an item whose text matches an old item keeps its tick (each old item lends its tick once). While the task is claimed its worker ticks by number, so every old item must stay at its position (new items go after the last; `BadTask` otherwise). A changed `files` or `depends` on a claimed or in-progress task is checked as `claim_task` checks it (`FilesOverlap`, `SerialFiles`). Neither touches the stage, the claim or the ticks of other items: stages move only through `claim_task`, `move_task` and `release_task`, ticks only through `tick`, exactly as before. `remove_task` deletes a task that is `backlog`, `spec`, `planned`, `blocked` or `done`, unclaimed, and that no other task depends on and that has no open question (`CantRemove` says which of these failed); its id is never given out again. `set_rules` replaces the rules (one line each; blank ones dropped) and, when given, the intro, which may not contain a line that reads as a board heading (`# Board:`, `## Rules`, `## T<n>: …`). Every change is one transaction with its event; the event's `agent` is none, or `you` from the dashboard (an edit isn't the claimed agent's doing).

`TaskView` = the task's fields plus `ready`, `claim {agent, level, branch, session, since}`, `stage_since`, `blocked_reason`, `approved`, `needs_you_reason` (null outside needs-you) and `start_requested` (left out when none). Every tool can also fail with `NoProject` or `Storage`. An error becomes an MCP tool error whose text is the message. Arguments that don't fit a tool's schema also come back as a tool error (not a JSON-RPC `invalid params` error), with text naming the field. Answers are JSON text; there's no structured output yet, because the output types have no schemas.

### Overlap and serial files
A task is at work in `building`, `verifying` or `review`. `claim_task`, `ready`/`next_ready`, the dashboard's start (a `planned` task moved to `building`) and `edit_task` decide the same way, from the main checkout's `hive.toml` read at each call ([`[organiser] overlap`](components/organiser.md#overlapping-tasks), `project.serial_files`):
- `overlap` other than `"rebase"` (the default): `FilesOverlap` when `files` could meet a task at work, unless one of the two depends on the other.
- Either setting: `SerialFiles` when both this task and one holding serial files can change one, the same one or not, whatever `depends` says. A task holds them while at work, and while in `needs-you` or `blocked` with an open claim: `T5 touches serial files (Cargo.lock), and so does T2 in progress: they run one at a time`, or `…, and so does T2 (claimed, waiting): they run one at a time, so T2 must be done or released first`. `move_task` isn't checked, so a send-back to `building` always goes through.
- `edit_task` refuses only what the edit adds or widens: a task it didn't meet before, or a new pattern that reaches further than the old ones.
- On Windows and macOS patterns are compared ignoring case.
- `"rebase"`: meeting `files` are allowed. `list_tasks`, `next_ready` and `claim_task` answer each such task (planned with its dependencies done, or at work) with `overlaps: [{task, files}]`, the other task's patterns that meet its own; `GET /api/projects/{p}` carries the same on its `tasks`. A planned task that serial files hold back has none. The field is left out when there is nothing to list, so older readers see what they did before. No event or database change.

### Asking for more files
A session building a task that needs a file outside the task's `files` asks with `widen_files(id, globs, why)`. hived decides at once, in one transaction, and answers `Widened {granted, task, added, overlaps?, refused?, question?}`, where `task` is the task as `list_tasks` shows it.

- **Who:** only the session holding the task's open claim, whatever stage the task is in. No claim is `NotClaimed`; a claim held by another session, or by one hived can't identify, is `BadTask`. A caller and a claim that both have no session id count as the same.
- **Input:** `globs` follow the rules for `files` ([changing the board](#mcp-tools)), at least one; `why` is one non-empty line. Each glob is a path from the project root, with `./` and doubled slashes dropped. One that could name a file some other way is `BadTask`: a leading `/`, `\` or `~`, a `:`, a `$` at the start, a segment ending in a dot or space, a Windows short name (`HIVE~1.TOM`), a wildcard or brace that can stand for `..`, a segment that can be empty (`docs/{,sub}/a.ts`: give both paths), one that can stand for `.` when the path without that segment could reach a file of rule 1 (`[.]/hive.toml`; `app/[...slug]/page.tsx` is fine), and a `\` anywhere but on Windows. An empty choice in braces counts: `hive.toml{,.bak}` could be `hive.toml`. Anything else is `BadTask` too, and nothing changes. Any `files` pattern, here and in `add_task` and `edit_task`, is at most 4096 characters. A glob the task's `files` already cover is dropped. When none are left the answer is `granted: true` with `added: []`, and there is no event.
- **Granted:** the globs join the end of `files` and `task.files {added, why}` records them. The stage, claim, ticks and risk stay as they are.
- **Refused:** `granted: false`, `added: []`, `files` unchanged. It is all or nothing: one refused glob refuses the request. `refused` is one line saying why, `overlaps: [{task, files}]` names each task in the way and its patterns that meet the globs (serial files name the `serial_files` entries), and `question` is the question hived opened for the organiser with the task, globs, `why` and refusal in it. A refusal is an answer, not a tool error, because the question is kept.
- **The question** carries the task but doesn't move it to `needs-you`, so the session goes on with what isn't blocked. While a question from the same request is open, asking again answers with that one. hived keeps the globs with the question, so the same request is the same task and globs, not the same words.
- **A yes adds the globs.** When you answer with the Yes option, or just `yes`, hived adds them in the same transaction, whatever rule 1 says, and sends `task.files`. The organiser's `decide("answer")` does the same, but is refused (`NotDecided`) for a question refused under rule 1: that one is yours. Rule 2 is checked again first: if another task still has the files, nothing is added, and the answer the session gets says so, so it asks again once that task is out of the way. The session is told either way. Any other answer adds nothing, and `answer` called by a session never does.
- **A grant settles it.** When every glob of an open question is in the task's `files`, by a later `widen_files` or an `edit_task`, hived answers the question itself in the same transaction, so it doesn't hold up the merge.
- **`edit_task` is no way round:** a session that builds tasks (in a linked worktree, holding a claim, or one that claimed this task before) can't add globs that rule 1 refuses (`BadTask`, naming `widen_files`), globs that meet an open question whose yes you sent back (`BadTask`), or add a dependency when either task has an open claim, unless it holds both claims (`BadTask`), since rule 2 skips tasks that depend on each other. The organiser and you can.
- **Sending back** the organiser's yes takes the globs it added out of `files` again, with `task.files {added: [], removed, why}`, and reopens the question. While it is open, a request that meets its globs is refused with that question: you answer first.

What is refused, in this order:
1. **hive's own rules**, under every setting: globs that could match `hive.toml`, `.claude/settings.json`, `.claude/settings.local.json`, anything in the root `hooks/` or `.claude-plugin/` (its manifest starts hived and can declare hooks), or a root `scripts/` file starting `gate`, `pause`, `lib`, `run-checks`, `event`, `lifecycle` or `post-edit` (what hive's gate, checks and hooks run; other scripts, such as `scripts/test-pause.sh`, aren't), and any glob with a `..` in it. A broad glob such as `**` or `*.toml` counts. hived never grants these itself.
2. **Files another task has,** decided as `claim_task` decides ([overlap and serial files](#overlap-and-serial-files)), counting only the new globs. With `overlap = "refuse"`, a task at work whose `files` meet them, unless one depends on the other. With `"rebase"` that is granted, with the same `overlaps` as a warning to rebase at merge. Serial files are refused under either setting.

**`widened`:** `[{files, why, ts}]`, oldest first, the grants on a task whose globs are still in its `files`, each glob under its latest grant. It is on the answers that carry `overlaps` and on the project route's `tasks`, and left out when empty. The dashboard and panel cards show it. `task.files` posted to `POST /events` is marked `unverified` and never counts.

### Conveyor: risk and decisions
What it is for: [conveyor mode](components/organiser.md#conveyor-mode).

**`risk`** is `low`, `medium`, `high` or none. hive rates tasks; a task with none is never decided on, it is rated first. With it go `risk_reason` (one line), `risk_by` (`you` when it is the level you set, else `hive`) and `asks`, why the task asks under every setting: `data-loss`, `money`, `outside`, `security`, `check`, `spec`, `sent-back` (you sent back a decision on it) or `proposed` (a session building another task added it). hived alone sets the last two. They are on each task that has them in the answers of `list_tasks`, `next_ready`, `claim_task`, `add_task` and `edit_task`, the task routes and the project route, and left out otherwise. `hived export` prints none of them.
- You (the dashboard routes) may set any level or clear it (`risk: null`), with or without a reason. Setting one clears `asks` when it is `sent-back` or `proposed`, also when the level stays the same; the others are about what the task does, so they stay, with their reason unless you give another. Clearing the level clears everything. The level you set is the floor for sessions.
- A child (a session in a linked worktree, or holding a claim, or for one task any session that ever claimed it) rates nothing. It may add a task with no level or as `high`, and with conveyor on the task is then `high` and `proposed`.
- Any other session gives a level, with conveyor on always with a one-line `risk_reason` (`BadTask` without): on a new task, on one that has none, or to raise one. Only `decide`'s `rate` lowers one.
- Changing a task's other fields leaves its rating as it is.
- With conveyor on, a session can't remove a task that has `asks` or a level you set unless it is done (`CantRemove`), and a child can't take the last pattern that meets hive's own rules (below) out of a task's `files` (`BadTask`).

**Allowed** (`[organiser] autonomy`, read from the main checkout's `hive.toml` at each call: `careful` low, `balanced` low and medium, `hands-off` all; anything else is `careful`). One check says whether hive may decide on a task, for `decide` and for `with_organiser` alike. It may not when, in this order:
1. the task has `asks`, or you sent back a decision on it and haven't set or cleared its risk since;
2. its `files` could match `hive.toml`, `.claude/settings.json` or `.claude/settings.local.json` in the project root, or one of them has a `..` in it;
3. it has no `risk`;
4. `autonomy` doesn't allow its `risk`;
5. it is in `needs-you` for `gate-exhausted`, not for the first time.

The refusal (`NotDecided`) says which, with the task's reason. What hived can't see (the rest of the [always-ask list](components/organiser.md#what-always-asks)) the organiser marks with `rate` and `asks`.

**`decide`** is the organiser making a call for you: hived does it and records it in one transaction. It is refused (`NotDecided`, with the reason) unless the main checkout's `hive.toml` has `[organiser] conveyor = "on"`, when `reason` isn't one line, on an item you hold (a `pass` or a send-back since the task came to wait, or ever for a question), and for a child: a session whose folder is in a linked worktree, or that holds an open claim in the project. hived can't prove who else is calling: any other session in the main checkout passes.

| `action` | Takes | Does |
|---|---|---|
| `start` | A `planned`, ready, allowed `task` with `files` and at least one done-when item, not already started with no claim, release or move since; not while paused | Records only |
| `merge` | An allowed `task` in `needs-you` for `merge`, with no open question and every manual item ticked by you, by `decide` or by a session in the main checkout that never claimed the task, when `[workflow] needs_you` is `failures` or `manual-checks`; not while paused | Records only |
| `answer` | An open `question` and `text`. Its task is allowed; on no task, the session that asked has claimed no task that isn't, and isn't in a linked worktree without a claim. `question.open` and `task.tick` carry `worktree: true` from a session in one | Answers it, as `organiser` |
| `tick` | An allowed `task` and `item`, an unticked manual item | Ticks it, `by: "organiser"` |
| `settle` | `text`, and an allowed `task` if it is about one | Records only |
| `pass` | A `task` in `needs-you` or an open `question`, whatever the risk | Records that it is yours now |
| `rate` | A `task` that isn't done and `risk`, or `asks` (not `sent-back` or `proposed`), which makes it `high`. Not below `risk_person`, not on a task that already has `asks`, not from a session that ever claimed it, and something must change. Also while paused | Sets `risk`, `risk_reason` (the `reason`) and `asks`; records `risk`, `was`, `asks` |

**Sending one back** (`POST …/decisions/{event}/return`) writes `decision.returned` from you, sets the task's `risk` to `high` and its `asks` to `sent-back`, unless it already has `asks` for what the task does, which stays (so nothing on it is allowed until you set or clear its risk, or for those clear it), reopens the question of an `answer` (taking out any [files its yes added](#asking-for-more-files)), and unticks the item of a `tick` unless the task is done. It is an [action](components/dashboard.md#actions-reach-the-session-theyre-for-t17) for the organiser, delivered even when the task is done. A `pass` can't be sent back.

Only `decide` and that route write trusted events of these two kinds. One that comes in over `POST /events` or an events file is marked `unverified`, and is never listed, returned or delivered. `merge.approved`, `task.tick`, `task.files` and `needs-you` are marked the same way: a posted approval approves nothing, and `decide("merge")` ignores a posted tick or reason (a posted `needs-you` still changes the reason shown).

## HTTP
Binds 127.0.0.1 only, port 7473; `HIVE_PORT` overrides it, matching the hooks. Errors are `{"error": "<message>"}`. Every route checks `Host` (`421` for any other host). A route marked Token needs the `X-Hive-Token` header, the token in `~/.hive/token`: `401` when it is missing or wrong.

| Route | Answer |
|---|---|
| `GET /` | The [dashboard](components/dashboard.md) |
| `GET /assets/{file}` | The dashboard's CSS and JS. Built into the binary; `HIVED_ASSETS=<dir>` serves them from disk instead, so changes show without rebuilding |
| `POST /events` | Body: one `Event`. `202 {"id": n}`; `400` when it doesn't parse or validate |
| `POST /records` | Body `{project, kind, text, task?, branch?, role?, level?, session?, ts?, key?}` (`key`: the sender's random id, up to 64 of `A-Za-z0-9-_`; the same one again answers the first record's id; an unknown `level` counts as none): saves a [task record](components/handover.md#task-records). `202 {"id"}` (the latest record's id when it is the same brief, report or review again); `200 {"saved": false, "why"}` (unknown project, no task for it, a report that isn't the branch's task or has no branch, no text, the task's records deleted since its `ts`); `415` unless `Content-Type` is `application/json`; `400`; `413` over 4 MB. No token, `Host` checked. It never answers stored text |
| `GET /api/records`, `GET /api/projects/{p}/records` | `?task=&kind=&q=&limit=`: `{records: [RecordHit], total}`, newest first, across projects or in one (`404` unknown project). Every word of `q` must be in the text, or the task's id or title; case is ignored (ASCII). `limit` 1–100, default 20. `RecordHit` = `{id, project, task, kind, ts, role, level, session, branch, bytes, cut, redacted, version, versions, extract}`. Token; `Cache-Control: no-store` |
| `GET /api/projects/{p}/records/{id}` | The record with its `text` instead of the extract; `404` when the project has no such record. Token |
| `DELETE /api/projects/{p}/tasks/{id}/records` | `{"deleted": n}`: that task's records and nothing else, also for a task no longer on the board. Token |
| `POST /gate` | A stop gate asks for a slot, or says it still holds one ([the gate queue](#the-gate-queue)). `200 {granted, position, running, since}`; `400` when the body doesn't parse, or `id` or `project` is empty or over 400 bytes. No token, like `/events`; `Host` is checked (`421`) |
| `POST /gate/release` | Body `{id}`: the gate is done, or leaves the line. `200 {"released": id}`, also for an id the queue doesn't hold; `400` as above. No token |
| `GET /api/projects` | `[ProjectSummary {name, root, agents_active, counts, needs_you}]` |
| `GET /api/build` | `Build {version, commit, built, schema, started, pid}`: the serving hived (T19). `built` is Unix seconds, `started` a timestamp; the dashboard footer shows it |
| `GET /api/presets` | `[{name, title, summary, toml}]` from `templates/presets/` |
| `POST /api/handover` | Body: the asking hived's `Build`. If it is newer (higher `schema`, then later `built`), `200 {"handed_over": true, "from": Build}` and this web server stops (streams end; an `--mcp` keeps its MCP session, a plain `hived` exits); else `409` and nothing changes. Token. [Starting it](components/hived.md#starting-it) |
| `GET /api/projects/{p}` | `ProjectState {name, root, tasks, rules, agents, needs_you, open_questions, events}` (`rules` is `BoardRules`) or `404`. `events` = latest 100, oldest first. Also `paused: {since, by}` while paused (left out otherwise), `gates: [{branch?, agent?, state, position, task?}]` while a stop gate of this project runs or waits (left out otherwise; [the gate queue](#the-gate-queue)), and `overlaps`, `widened`, `risk`, `risk_reason`, `risk_by` and `asks` on tasks that have them. `conveyor: {on, autonomy?, decisions, with_organiser, yours?}` (`autonomy` only while on; `yours` maps a task's id to why it is yours when its rating doesn't say, 2 and 5 in the [list](#conveyor-risk-and-decisions)) while conveyor is on or there are decisions: the newest 30 decisions (`pass` left out), and the ids of the needs-you items the organiser has first, until the task moves, it passes them on or you send one back (an item counts by its question's id, else its task's). `needs_you` on `GET /api/projects` leaves those out |
| `GET /api/projects/{p}/events?after=&task=&kind=&limit=` | `[Event]`, oldest first. `after` is an event id, `kind` a comma list of kinds, `limit` 200 by default and at most 1000; `400` for a bad filter, `404` for an unknown project. A task's whole timeline comes from here |
| `GET /api/projects/{p}/settings` | `{toml, values, etag}` of the main checkout's `hive.toml`; `values` by `"section.key"` |
| `PUT /api/projects/{p}/settings` | Body `{values, etag}`: sets those keys and keeps the rest of the file. Answers like `GET`; `409` if the file changed since `etag`. Sends `settings.changed {keys}` when a value changed. Token |
| `POST /api/projects/{p}/pause` | Body `{by?}`: `{paused: {since, by}}`. Sends `project.paused` once. Token |
| `POST /api/projects/{p}/resume` | Body `{by?}`: `{paused: null}`. Sends `project.resumed` if it was paused. Token |
| `POST /api/projects/{p}/tasks/{id}/move` | Body `{to, reason?}`: `move_task` as you, the `TaskView`. Planned → building records `start.requested` instead and answers `{requested: true, task}`. Token |
| `POST /api/projects/{p}/tasks/{id}/tick` | Body `{item, done?}`: `tick` as you. `TaskView`. Token |
| `POST /api/projects/{p}/tasks/{id}/release` | `release_task` as you. `TaskView`. Token |
| `POST /api/projects/{p}/tasks/{id}/approve` | Body `{note?}`: approves the merge, sends `merge.approved`. `400` when not in needs-you, `409` when already approved. `TaskView`. Token |
| `POST /api/projects/{p}/questions/{id}/answer` | Body `{text}`: `answer` as you. `Question`. Token |
| `GET /api/projects/{p}/deliveries` | `[Delivery {event, kind, task?, question?, to: {session?, organiser}, text, since, gone}]`, oldest first. No token |
| `POST /api/projects/{p}/deliveries/{event}` | Body `{session}`: that session takes the action. The `Delivery`; `404` not pending, `409` taken or meant for another session. Token |
| `POST /api/projects/{p}/deliveries/{event}/return` | Body `{session}`: gives it back. `{returned: event}`. Token |
| `GET /api/projects/{p}/rules` | `BoardRules {intro, rules}` |
| `PUT /api/projects/{p}/rules` | Body `{rules, intro?}`: `set_rules` as you. Token |
| `POST /api/projects/{p}/tasks` | Body as `add_task`: the new `TaskView`. Token |
| `PATCH /api/projects/{p}/tasks/{id}` | Body as `edit_task` without `id`: `TaskView`. Token |
| `DELETE /api/projects/{p}/tasks/{id}` | `remove_task` as you: the removed `TaskView`. Token |
| `POST /api/projects/{p}/decisions/{event}/return` | Body `{note?}`: sends the organiser's decision back, as you. The `Decision`; `404` no such decision, `409` already sent back, `400` a `pass`. Token |
| `GET /api/projects/{p}/stream` | Server-sent events: `id: <event id>`, `data: <Event JSON>`; polls `Store::events_after` every 500 ms. Starts after the browser's `Last-Event-ID`, else after `?after=<id>` (a browser can't send `Last-Event-ID` on its first connection), else after the newest event. When the project's gates change it also sends `event: gate`, `data: {"kind":"gate.queue"}`, with no `id` (and once on connecting, if the project has had a gate since this hived started): read the project again. `404` for an unknown project |

The command line: `hived export <project>` says on stderr that task records are not included; `hived import-briefs [<folder>]` imports done briefs as records, once each.

`counts` always has every stage. `needs_you` items: `{reason, task?, question?, detail, since}`, oldest first. The routes read through the `Store` trait; `SqliteStore` (H1) implements it, and H5 wires it into `main.rs` with `http::bind(port)` and `http::serve(listener, store)`. Write-route errors: `400` `BadTask`, `404` unknown task, `409` `CantRemove`. Imports of `.hive/events.jsonl` skip events already stored (same in every field), so an event that reached both hived and the file is kept once.

### The gate queue
The stop gates take turns ([one gate at a time](components/hooks.md#one-gate-at-a-time)). The queue is in the serving hived's memory: no table, no stored event.

`POST /gate` is both the request and the heartbeat (every 2 s):

| Field | |
|---|---|
| `id` | Unique to one run of one gate. Required |
| `project` | Required |
| `branch?`, `agent?` | Shown in `gates`; `branch` picks the task's card |
| `session?` | Accepted, not shown anywhere |
| `max_parallel?` | The project's `[checks] max_parallel`: a whole number from 1, or its digits as text; anything else is 1. The latest check-in's value counts |
| `state` | `"waiting"` or `"running"`. Required |
| `since?` | The `since` of an earlier answer, so a rejoining gate keeps its place. 0 is ignored, and a time in the future counts as now |

Answer: `granted`; `position` among the waiting, from 1, and 0 once granted; `running`, the slots in use on the machine; `since`, when the gate joined, in Unix milliseconds.

- A waiting gate is granted when it is first in line (oldest `since`), fewer gates are running than its own `max_parallel`, and the queue isn't pausing.
- The queue pauses (grants nothing) for 5 s after hived starts, and for 5 s after a running gate's entry is dropped for silence.
- A `"running"` check-in is taken as running, whatever the queue held or the limit: it is how gates come back after a restart.
- An entry not heard from for 30 s is dropped.
- A released `id` is remembered for 30 s: a late heartbeat in that time gets `granted: false, position: 0` and isn't queued again. After that it would join as new.

In `gates`, `state` is `running` (`position` 0) or `waiting` (its place in the machine's line), running first; `task` is the one whose claim is on `branch`, left out when there is none.
