# Roles and levels

[← plan](../PLAN.md)

**Principle:** every piece of work goes to the right **role** at the right **level**. A role is the kind of job (designer, developer, tester); a level is how senior the agent doing it is (Lead, Senior, Junior), which sets the model and how much it's trusted. They're independent: you wouldn't ask a developer to design a UI or to test their own work, or an analyst where the project should go, but any of them can be junior or senior.

## Roles

| Role | Does | Never does | Default level | Agent |
|---|---|---|---|---|
| **Product** | Direction, scope, priorities, what "done" means for users; approves specs | Writes code, chooses libraries | Lead | `product` |
| **Architect** | Shared interfaces, structure, library choices; breaks specs into the board | Builds features | Lead | `planner` |
| **Designer** | UI and interaction design, mock-ups, the look; checks built UI against the design | Writes production code | Senior | `designer` |
| **Developer** | Builds one task to its spec and design | Changes the spec, the design or the tests' intent | Senior | `implementer` |
| **Tester** | Tries to break things; writes tests; runs manual-check steps it can automate | Fixes the code under test | Junior | `tester` |
| **Reviewer** | Finds bugs and rule breaks in a change | Edits files | Lead | `reviewer` |
| **Analyst** | Measures: benchmarks, usage, data; reports numbers with method | Decides direction | Junior | `analyst` |
| **Writer** | Docs, READMEs, release notes | Changes behaviour | Junior | `writer` |

Each role is a subagent with its own short prompt and **only the tools its job needs**: the Reviewer can't edit, the Designer gets the browser to look at what it designs, the Analyst can run benchmarks but not change code.

## Which role does what

| Stage | Role |
|---|---|
| `spec` | Product (what and why), Architect (how it splits) |
| design step, and the check of the built UI (UI tasks, with `[workflow] design_review = "ui-tasks"`) | Designer, run inside `/hive:build` |
| `building` | Developer (or the task's own role), then the gate |
| `review` | Reviewer and Tester, run by `/hive:review` |
| measurement tasks | Analyst |
| docs tasks | Writer |

A task names its role with an optional `role` field on the board (one of the eight names, lower case; none means Developer). `/hive:plan` sets it on design, measurement, docs and other non-building tasks, and `/hive:build` runs the agent for it. hived stores it (`tasks.role`) and refuses an unknown role (`add_task` and `edit_task` answer `BadTask`).

## Levels

| Level | Model | Trusted to |
|---|---|---|
| **Lead** | `opus` | Set direction, change contracts, approve plans for you to sign off, review |
| **Senior** | `sonnet` | Build and design inside a task's limits |
| **Junior** | `haiku` | Tests, measurements, docs, formatting |

A project can move any role to another level in its settings (`[roles] <role> = "lead"`), for example running the Developer at Lead for a hard project; `/hive:build` then runs that role's agent on the level's model. `[roles] enabled` switches roles off: `/hive:plan` uses only the roles listed. With `[workflow] design_review = "ui-tasks"`, `/hive:build` runs the Designer before a UI task is built and has it check the result. The dashboard shows a claimed task's level, and its role when one is set.

## Keep it lean
Every hand-off between roles costs time and context. Projects switch roles on or off ([settings](settings.md)); a new role is added only when a real gap shows up, and logged in [lessons](lessons.md).
