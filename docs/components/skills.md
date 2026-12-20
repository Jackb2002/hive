# Skills

[← plan](../../PLAN.md)

| Skill | Input | Does | Output |
|---|---|---|---|
| `/hive:plan` | `project.spec` from `hive.toml` | Runs the planner agent: contract tasks first, then tasks that can run in parallel with no overlapping `files` | `.hive/board.md` |
| `/hive:build T<n>` | A task id | Checks dependencies are done, creates the task's branch if on main, moves the task to `building`, hands it to the implementer, reports against `done-when` | Code on the task's branch; task → `review`, or `needs-you` while manual checks are unticked |
| `/hive:review` | Current branch | Runs reviewer and tester agents on the diff against the main branch, sorts findings by severity | Findings list; fixes on request |
| `/hive:roundup` | none | Builds the project summary from its docs, board, questions and git ([details](roundup.md)) | `ROUNDUP.md`; optionally a published page |
| `/hive:ask <question>` | A question | Records something you're unsure about | Entry in `.hive/questions.md` |
| `/hive:handover [focus]` | Optional task id, milestone or area | Writes a brief for a new session from the docs, board, questions, git and this conversation ([details](handover.md)) | `docs/handovers/<focus>.md` |
| `/hive:status` | none | Reads the board: what's ready, in progress, blocked, and what can start in parallel | Summary in chat |

Source: `skills/<name>/SKILL.md`.

## Later
- `/hive:merge`: merge a reviewed branch, re-run the gates, mark the task done.
- `/hive:retro`: draft a [lessons](../lessons.md) entry from the session.
