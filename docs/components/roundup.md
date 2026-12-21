# Roundup

[← plan](../../PLAN.md)

**Why:** after a break, or with parts of the plan you're unsure about, you need one place that says where the project stands, how it fits together, what's next and what's undecided, without rereading every doc.

**What:** a generated summary of a project, made from its own files. It's never edited by hand; regenerate it instead. Your own notes go in hived's open questions (`/hive:ask`), which the roundup reads.

## Sources it reads
| Source | Gives |
|---|---|
| `project.spec` (master doc) and the docs it links | What the project is, its parts, milestones |
| hived's `roundup` and `list_tasks` | Task counts by stage, what's ready, what's blocked |
| hived's open questions (`roundup`) | Open questions and decisions (asked by people and agents) |
| Lessons log, if the project has one | Recent lessons |
| `git log` / `git status` | Recent work, uncommitted changes |
| `hive.toml` + last gate result | Whether checks currently pass |

## Output: `ROUNDUP.md` in the project root
Fixed sections, each short and linking to the doc that has the detail:
1. **In one paragraph:** what this is and where it stands.
2. **How it fits together:** the main pieces and how they connect.
3. **Status:** done / in progress / next, by milestone.
4. **Open questions:** from hived, plus gaps or contradictions found in the docs.
5. **Risks and untested assumptions.**
6. **Glossary:** the terms the docs use that a newcomer wouldn't know.
7. **Next step:** the single most useful thing to do next.

When a tool for publishing pages is available (the Claude desktop app's artifacts), the skill also offers to publish the roundup as a visual page and keeps its link in `.hive/roundup-url`, so later runs update the same page.

## Across hive's pieces
| Piece | Roundup support | Version |
|---|---|---|
| `/hive:roundup` skill | Generates `ROUNDUP.md`, optionally publishes the page | v0 |
| `/hive:ask` skill | Opens a question in hived ("I'm not sure about X"); a `.hive/questions.md` file in v0 | v0 |
| hived | `roundup()` tool returning the status part as data, so it's always current | v1 |
| Panel mod | A Roundup tab: status, open questions, next step | v2 |

## Questions
Questions live in [hived](hived.md): `ask(question, task?, about?, context?)` opens one (`Q<n>`), `answer(id, text)` records the decision and why, and `roundup()` lists the open ones ([contract](../hived-contract.md#mcp-tools)). Answered questions stay in hived as a record of decisions.

`about: hive` marks a question about hive itself (a skill, agent, hook or format misbehaving) rather than the project being built. The dashboard and panel show them with the rest; the hive session answers them and logs a [lesson](../lessons.md).
