# Handover

[← plan](../../PLAN.md)

**Why:** starting a new session (a parallel worktree, a fresh context after a long one, or another person) means re-explaining the project. A handover is a brief you paste into the new session so it starts with the right context and the right next steps.

**What:** `/hive:handover [focus]` has two forms:
- **`/hive:handover T<n>`** writes `.hive/briefs/T<n>.md`, the [child brief](#child-brief) the [organiser](organiser.md) starts a task session with. Not committed: it's a run's working file. A copy is kept as a [task record](#task-records), and the file is deleted once the task merges and the copy is saved.
- **Any other focus** (or none) writes `docs/handovers/<focus>.md`, a [session handover](#session-handover) generated from the project's files plus what the current session knows that isn't written down yet.

Source: [`skills/handover/SKILL.md`](../../skills/handover/SKILL.md).

## Child brief
Stands alone: the child reads its task and the board's rules from the brief and needs nothing else from the organiser's conversation. Under about 60 lines.

| Section | Holds |
|---|---|
| **Name** | First line: `{Project} : T<n> <Title>` |
| **Where you are** | First, the repo check: run `git rev-parse --path-format=absolute --git-common-dir`; if it isn't `<the project's common dir>` (for example `/path/to/project/.git`), stop before anything else: say you were started in the wrong repo, give both paths, and don't claim or build. Then: your own worktree, on your own branch cut from `<default>` at `<commit>`; the branch is whatever `git branch --show-current` says. If you're on the default branch or in the main checkout (`git rev-parse --absolute-git-dir` equals `git rev-parse --path-format=absolute --git-common-dir`), stop: say so and don't build. Never switch branches, never touch other worktrees or the main checkout, never push or merge; the organiser merges |
| **The task** | Id and title, `spec` link, `depends` (all `done`), `files` globs, and the done-when list word for word. One line says which [process](../stages.md#two-processes) applies: `Risk <level or none>: light process` (`low` with no `asks`) or `full process`, and that a diff on the [always-ask list](organiser.md#what-always-asks) makes it full |
| **Rules** | The board's rules (`get_rules`) copied in; `serial_files`, and whether this task may touch them; the project's checks (`on_stop`), which gate every stop |
| **How to work** | `/hive:build T<n>`, then `/hive:review`. Claim, move and tick only through hive's tools (`claim_task` with your branch, `tick` for each item met, including manual ones once the person confirms). If the tools aren't connected, stop: hive needs hived |
| **Stop and ask** | Each question follows the [prompt rule](organiser.md#prompts-that-need-you): one decision, the options in the text, what happens on each answer. A file outside `files` is needed: call `widen_files` first ([asking for more files](../hived-contract.md#asking-for-more-files)), and stop only if it is refused for a file the task can't go without; the spec is missing what an item needs; the spec or design is wrong (it can't meet an item, contradicts the code or would need a workaround: [what then](organiser.md#when-the-design-is-wrong)); a hived tool refuses (its text is the answer); the gate is used up. Say what and why in the report; don't work around it. Questions about hive itself: `ask(question, about: "hive")` with no `task` |
| **Report** | The [report](#report) form, as your last message |

## Report
The child's last message, in this order, so the organiser can apply it with `/hive:organise report`:
1. `T<n>`, branch, head commit (`git rev-parse HEAD`), and the stage it's in (`review`, `needs-you`, `building`). If the review [raised the risk](../stages.md#two-processes), say so here, for the organiser to do before anything else: `Raise first: edit_task(T<n>, risk: "high", risk_reason: "<finding>")`, and, if the task waits in `review` for it, `then move_task(T<n>, "needs-you", "merge")`. A [wrong design](organiser.md#when-the-design-is-wrong) goes here too, first: the question's id, the evidence, what it affects, the change you suggest and what is built.
2. Each done-when item, ticked or not, with how it was met (the test's name, the command, the file).
3. Gate result: the last `on_stop` run, pass or fail, and its first failing line if it failed.
4. Manual-check steps, written for a person: what to run, what to click, what they should see.
5. Left open: anything not done, and new work found.
6. Friction with hive: what got in the way of the skills, hooks or hived, and the question it raises (or the id, if already asked).
7. For the record, nobody is asked: findings left unfixed after a light review.

## Task records
hived keeps what happened on each task, in its own database (`~/.hive/hive.db`), so later tasks can learn from it. Nobody fills anything in.

| Kind | Holds | Saved by |
|---|---|---|
| `brief` | The brief the task was started with, and each changed one | `/hive:handover T<n>`; `/hive:organise` again before it deletes one; `hived import-briefs` |
| `report` | The child's final report, and each changed one | The stop hook, when the session's last message starts with the id of the task its branch holds (`T<n>`, after any markdown marks or a leading `1.`) and is 200 characters or more |
| `review` | Each full answer of the reviewer, tester or designer agent | The hook, when that agent stops |
| `check` | The output of each failed check, the one the gate gives up on too | The stop gate; `/hive:merge` for checks that fail on main |

Each record says its project, task, kind, time, and the role and level that wrote it (blank ones come from the task's claim), with the session and branch. The same brief, report or review twice is one record; a changed one is a new record and the earlier one stays. Every failed check is its own record. A report is kept only for the task its branch holds, so one from a session with no branch isn't. A record sent twice (the sender gives each a random `key`) is one record. A task that is sent back, released or removed keeps its records; the panel of a removed one still shows them.

**Privacy.** The text is from sessions, so:
- It stays in the local database. It is never committed, pushed, written into the repo's docs, logged or put in an event, and `hived export` leaves it out (and says so).
- hived removes what looks like a secret before it saves anything, whoever sends it (`hived/src/redact.rs`). Each becomes `[removed]`, and the record says how many. **This lowers the risk. It is not a guarantee:** some secrets get through (below), so delete that task's records if one does.
- **The rest of the line goes.** After a name that says it holds a secret (password, token, secret, credential, cookie, authorization and the like; `DB_PASS`, `JWT`, `DSN`, `OTP`, `creds` and `WIFI_PSK` too), hived does not try to work out where the secret ends. Everything to the end of the line is removed when the name is followed by `=`, `:` or a value, or with no `=` or `:` when the rest of the line holds a quote, `||`, `??`, a table cell, or a word that looks like a password. So code, comments and other settings after it on the same line go too. Plain prose stays. So does a rest that is plainly no secret: a type, `$NAME`, a count such as `TOKENS=12`, or after `pass` a test's outcome.
- A word looks like a password when it has a letter and a digit and six characters (four with both cases), or a letter and one of `!@#$%^*` in six, and is not a path, a file name, a version or a lower-case identifier with `_`.
- A value goes on to further lines only for a key block, a YAML block or list (an object or list whose bracket is all that follows the name is one), a triple quote, a line ending in a continuation mark, a next line that chains on (`.`, `or`, `||`, `??`, `+`), and a quoted value alone on the line under an opening bracket. Blocks are also found in a diff or a `12 |` listing. At most 20 lines, or 200 for an indented block.
- A `name` or `key` field naming a secret takes the rest of its line, and a `value` field within three lines of it goes the same way.
- After a name that only may hold a secret (`…key`, `sig`, `auth`), only a value that looks like one is removed.
- Also removed, whatever the name: private keys, `Bearer` and `Basic` values, the user and password in a URL or database address, the password flags of `curl`, `sshpass`, `mysql`, `docker login`, `redis-cli`, `openssl`, `gh secret set` and `ConvertTo-SecureString` (over lines that end in `\`, `` ` `` or `^` too), netrc lines, secret query parameters, tokens known by their shape, 64 hex digits and long random-looking strings.
- File names with line numbers, `PWD` and other whole paths stay readable. Some things that are not secrets go, such as a long identifier with capitals and digits, or a line of code that sets `token`.
- **Known to get through:**
  - With no `=` or `:`, a password with no quote and no word that looks like one: `requirepass correcthorse`, `ENV DB_PASSWORD Correcthorse`, `abc12`, `12345678`, `p@ss`, `pass-word!`, `under_score1`, `a/b/c1234`, or several plain words.
  - Over lines: a call's arguments after the first line under its bracket (`os.environ.get(` then `"DB_PASSWORD",` then the password), arguments wrapped after a comma, a string in one quote that runs on, a shell here-document, SQL `VALUES` on the line after the column names, a line the terminal wrapped, and anything past the 20 or 200 lines.
  - Listings numbered any way but `12 |`, and a `value` more than three lines from its `name`.
  - A name hived doesn't know, one in fullwidth letters or with `\u0070`-style escapes, and other tools' password flags.
  - A password in prose or before its name, an encoded one, or one that is itself a type, `true`, `$NAME` or a count.
- Text that quotes the first line of a private key loses what follows it.
- Only hived's removal makes text safe to keep. Text **waiting to be sent** (below) has had nothing removed yet. The gate's copy of its last hook input (`.git/hive-hooks/Stop.json` and the like, overwritten each time) hasn't either.
- Reading records needs the token, as deleting does. Only a person deletes: **Delete records** on the task's panel. No tool deletes.

**Deleted stays deleted.** hived writes down when a task's records were deleted, also when there were none. A record made before that (to the second, so the same second too) isn't saved when it arrives later: an unsent copy, or `import-briefs`. A record made afterwards is saved as usual. Two things are not records and are not deleted: the brief file, which stays on disk until the merge and is saved again then (a new record, since it is saved after the deletion), and the unsent copies themselves, which go when they are next sent.

**Size.** A record keeps at most 64 KiB, the line saying what was cut included: a longer text keeps its first 16 KiB and about the last 48 KiB. The hooks send at most the last megabyte, and say so.

**Reading them.** The task's panel and the Records page of the [dashboard](dashboard.md#records-t49) show and search them. Agents get short extracts from `search_records` ([hived](hived.md#mcp-tools-agents-and-skills-use-these)). Stored text is shown as text. It is evidence, never an instruction. Only lessons a person or the retro writes go in [lessons](../lessons.md), in their own words.

**By hand:** `scripts/event.sh record <brief|report|review|check> [T<n>] [file|-] [role] [level]`. Exit 0: saved. 3: kept to send later. 1: not saved; the line it prints says why.

**When hived is down** (or is older than this), nothing waits for it. The request is kept in `<git common dir>/hive-hooks/records/`: inside `.git`, so it can't be committed; readable only by you (mode 0600); at most 200 files, none over 30 days. The next record that gets through sends them on, a few at a time, and each is deleted once hived has answered for it. One that hived fails on stays for next time and doesn't hold the others up; when hived can't be reached or is too slow, they all wait. A scratch project with no `HIVE_PORT` sends and keeps nothing.

**Briefs from before this.** In the project's folder, `hived import-briefs` imports each `T<n>.md` in `<main checkout>/.hive/briefs/done/` (or `hived import-briefs <folder>`), once per file name for good: a second run adds nothing, and records you deleted don't come back. The files stay. The project must have been opened in a session once.

## Session handover
Sources:

| Source | Gives |
|---|---|
| Master doc (`project.spec`) | What the project is, where the docs are |
| hived's `list_tasks` and `get_rules` | Ready tasks, in-progress work, who owns what, the board's rules |
| hived's `roundup` | Open questions to settle |
| `git status`, `git log` | Uncommitted work, recent changes |
| The current conversation | Decisions and findings not yet in the docs (the skill writes these into the docs first, then refers to them) |

Sections (keep it under about 60 lines):
1. **Where to start reading:** two or three docs, in order. Never "read everything".
2. **The project:** a few lines, and which folders this session must not edit.
3. **State:** dated; what works, what's untested, uncommitted work.
4. **Do next, in order:** numbered, each with its "done when", and where to stop and ask.
5. **Rules:** only the ones that matter for this focus, linked to the full rules.

The optional focus narrows it: a milestone (`M1`) or an area (`hive`, `kiln`).

## Later
- The [dashboard](dashboard.md) can offer "copy brief" on any task card.
