# Handover

[← plan](../../PLAN.md)

**Why:** starting a new session (a parallel worktree, a fresh context after a long one, or another person) means re-explaining the project. A handover is a brief you paste into the new session so it starts with the right context and the right next steps.

**What:** `/hive:handover [focus]` has two forms:
- **`/hive:handover T<n>`** writes `.hive/briefs/T<n>.md`, the [child brief](#child-brief) the [organiser](organiser.md) starts a task session with. Not committed: it's a run's working file, deleted once the task merges.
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
