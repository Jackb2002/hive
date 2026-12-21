# Handover

[← plan](../../PLAN.md)

**Why:** starting a new session (a parallel worktree, a fresh context after a long one, or another person) means re-explaining the project. A handover is a brief you paste into the new session so it starts with the right context and the right next steps.

**What:** `/hive:handover [focus]` has two forms:
- **`/hive:handover T<n>`** writes `.hive/briefs/T<n>.md`, the [child brief](#child-brief) the [organiser](organiser.md) starts a task session with. Not committed: it's a run's working file, deleted once the task merges.
- **Any other focus** (or none) writes `docs/handovers/<focus>.md`, a [session handover](#session-handover) generated from the project's files plus what the current session knows that isn't written down yet.

Source: [`skills/handover/SKILL.md`](../../skills/handover/SKILL.md).

## Child brief
Stands alone: the child reads its task from the brief, not from its board copy, and needs nothing else from the organiser's conversation. Under about 60 lines.

| Section | Holds |
|---|---|
| **Name** | First line: `{Project} : T<n> <Title>` |
| **Where you are** | First, the repo check: run `git rev-parse --path-format=absolute --git-common-dir`; if it isn't `<the project's common dir>` (for example `/path/to/project/.git`), stop before anything else: say you were started in the wrong repo, give both paths, and don't claim or build. Then: your own worktree, on your own branch cut from `<default>` at `<commit>`; the branch is whatever `git branch --show-current` says. If you're on the default branch or in the main checkout (`git rev-parse --absolute-git-dir` equals `git rev-parse --path-format=absolute --git-common-dir`), stop: say so and don't build. Never switch branches, never touch other worktrees or the main checkout, never push or merge; the organiser merges |
| **The task** | Id and title, `spec` link, `depends` (all `done`), `files` globs, and the done-when list word for word |
| **Rules** | The board's `## Rules` copied in; `serial_files`, and whether this task may touch them; the project's checks (`on_stop`), which gate every stop |
| **How to work** | `/hive:build T<n>`, then `/hive:review`. With hived: claim, move and tick only through the tools (`claim_task` with your branch, `tick` for each item met, including manual ones once the person confirms), and never edit `.hive/board.md`, not even your copy. Without hived: don't edit `.hive/board.md` in this worktree; report stages and ticks instead |
| **Stop and ask** | Each question follows the [prompt rule](organiser.md#prompts-that-need-you): one decision, the options in the text, what happens on each answer. A file outside `files` is needed; the spec is missing what an item needs; a hived tool refuses (its text is the answer); the gate is used up. Say what and why in the report; don't work around it. Questions about hive itself: with hived `ask(question, about: "hive")` with no `task`; otherwise put them under friction |
| **Report** | The [report](#report) form, as your last message |

## Report
The child's last message, in this order, so the organiser can apply it with `/hive:organise report`:
1. `T<n>`, branch, head commit (`git rev-parse HEAD`), and the stage it's in (`review`, `needs-you`, `building`).
2. Each done-when item, ticked or not, with how it was met (the test's name, the command, the file).
3. Gate result: the last `on_stop` run, pass or fail, and its first failing line if it failed.
4. Manual-check steps, written for a person: what to run, what to click, what they should see.
5. Left open: anything not done, and new work found.
6. Friction with hive: what got in the way of the skills, hooks or hived, and the question it raises (or the id, if already asked).

## Session handover
Sources:

| Source | Gives |
|---|---|
| Master doc (`project.spec`) | What the project is, where the docs are |
| `.hive/board.md`, or hived's `list_tasks` | Ready tasks, in-progress work, who owns what |
| `.hive/questions.md`, or hived's `roundup` | Open questions to settle |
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
