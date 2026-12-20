# Handover

[← plan](../../PLAN.md)

**Why:** starting a new session (a parallel worktree, a fresh context after a long one, or another person) means re-explaining the project. A handover is a brief you paste into the new session so it starts with the right context and the right next steps.

**What:** `/hive:handover [focus]` writes `docs/handovers/<focus>.md`: a self-contained brief generated from the project's files, plus what the current session knows that isn't written down yet.

## Sources
| Source | Gives |
|---|---|
| Master doc (`project.spec`) | What the project is, where the docs are |
| `.hive/board.md` | Ready tasks, in-progress work, who owns what |
| `.hive/questions.md` | Open questions to settle |
| `git status`, `git log` | Uncommitted work, recent changes |
| The current conversation | Decisions and findings not yet in the docs (the skill writes these into the docs first, then refers to them) |

## Sections (keep it under about 60 lines)
1. **Where to start reading:** two or three docs, in order. Never "read everything".
2. **The project:** a few lines, and which folders this session must not edit.
3. **State:** dated; what works, what's untested, uncommitted work.
4. **Do next, in order:** numbered, each with its "done when", and where to stop and ask.
5. **Rules:** only the ones that matter for this focus, linked to the full rules.

## Focus
The optional argument narrows the brief: a task id (`T3`) for a parallel worktree session, a milestone (`M1`), or an area (`hive`, `kiln`). With a task id, the brief includes that task's spec link, `files` limits and done-when list.

## Later
- With [hived](hived.md), `/hive:build` with no id can generate a handover per claimed task automatically.
- The [dashboard](dashboard.md) can offer "copy handover" on any task card.
