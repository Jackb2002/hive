# Roundup

[← plan](../../PLAN.md)

**Why:** after a break, or with parts of the plan you're unsure about, you need one place that says where the project stands, how it fits together, what's next and what's undecided, without rereading every doc.

**What:** a generated summary of a project, made from its own files. It's never edited by hand; regenerate it instead. Your own notes go in the open questions file, which the roundup reads.

## Sources it reads
| Source | Gives |
|---|---|
| `project.spec` (master doc) and the docs it links | What the project is, its parts, milestones |
| `.hive/board.md` | Task counts by status, what's ready, what's blocked |
| `.hive/questions.md` | Open questions and decisions (written by people and agents) |
| Lessons log, if the project has one | Recent lessons |
| `git log` / `git status` | Recent work, uncommitted changes |
| `hive.toml` + last gate result | Whether checks currently pass |

## Output: `ROUNDUP.md` in the project root
Fixed sections, each short and linking to the doc that has the detail:
1. **In one paragraph:** what this is and where it stands.
2. **How it fits together:** the main pieces and how they connect.
3. **Status:** done / in progress / next, by milestone.
4. **Open questions:** from `.hive/questions.md`, plus gaps or contradictions found in the docs.
5. **Risks and untested assumptions.**
6. **Glossary:** the terms the docs use that a newcomer wouldn't know.
7. **Next step:** the single most useful thing to do next.

When a tool for publishing pages is available (the Claude desktop app's artifacts), the skill also offers to publish the roundup as a visual page and keeps its link in `.hive/roundup-url`, so later runs update the same page.

## Across hive's pieces
| Piece | Roundup support | Version |
|---|---|---|
| `/hive:roundup` skill | Generates `ROUNDUP.md`, optionally publishes the page | v0 |
| `/hive:ask` skill | Adds an entry to `.hive/questions.md` ("I'm not sure about X") | v0 |
| hived | `roundup()` tool returning the status part as data, so it's always current | v1 |
| Panel mod | A Roundup tab: status, open questions, next step | v2 |

## Questions file format (`.hive/questions.md`)
```markdown
## Q1: <question>
- status: open | answered
- about: project | hive
- raised: YYYY-MM-DD
- context: <doc link>
- answer: <once decided, with the decision and why>
```
Answered questions stay in the file as a record of decisions.

`about: hive` marks a question about hive itself (a skill, agent, hook or format misbehaving) rather than the project being built. Until [hived](hived.md) collects questions from every project in one place, the hive session reads these from each project's `.hive/questions.md`, answers them there, and logs a [lesson](../lessons.md).
