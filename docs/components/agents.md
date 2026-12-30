# Agents and levels

[← plan](../../PLAN.md)

The full model of roles and levels is in [roles](../roles.md). This page lists the eight agents, one per role. `planner` is the Architect's planning job, and `implementer` is the Developer.

## Levels
The level sets the model and what an agent is trusted to do.

| Level | Model | Allowed to |
|---|---|---|
| **Lead** | `opus` | Plan, change contracts, approve plans for you to sign off, review |
| **Senior** | `sonnet` | Build tasks inside their `files` limits |
| **Junior** | `haiku` | Tests, measurements, docs and formatting only |

## Roles
| Agent | Level | Job | Tools | Never |
|---|---|---|---|---|
| `planner` | Lead | Spec → board (`add_task`, `edit_task`, `remove_task`, `set_rules`); proposes a change to a [design found wrong](organiser.md#when-the-design-is-wrong) | Read, Grep, Glob, hive's board tools (`list_tasks`, `get_rules` and those four) | Writes code or files |
| `reviewer` | Lead | Finds bugs in a diff, and a spec that is itself wrong | Read, Grep, Glob, Bash (read-only git) | Edits files |
| `implementer` | Senior | Builds one task inside its `files` globs; stops when the design is wrong | All | Touches files outside its globs without saying so, or works around a wrong design |
| `tester` | Junior | Writes tests that try to break the code (in review, [full process](../stages.md#two-processes) only) | Read, Grep, Glob, Edit, Write, Bash | Changes code that isn't a test |
| `product` | Lead | Direction, scope, what done means | Read, Grep, Glob, Write, Edit | Writes code or picks libraries |
| `designer` | Senior | UI design, mock-ups, checks built UI against the design | Read, Grep, Glob, Write, Edit, Bash, browser tools | Writes production code |
| `analyst` | Junior | Benchmarks and measurements | Read, Grep, Glob, Bash | Edits the repo or decides direction |
| `writer` | Junior | Docs, READMEs, release notes | Read, Grep, Glob, Write, Edit, Bash (to run what its done-when names) | Changes behaviour |

Each agent plays one [role](../roles.md); `planner` is the Architect and `implementer` the Developer. A task's `role:` picks the agent, and `[roles] <role>` in `hive.toml` sets its level.

Source: `agents/<name>.md`; the level is set by the `model:` line. Keep each prompt short: the job, what to read first, what "done" means, what to return.

## Per project
`hive.toml` can override a role's level, for example to run the Developer on `opus` for a hard project:
```toml
[roles]
developer = "lead"
```
The older `[agents] <agent>` key (for example `implementer = "lead"`) still works, but `[roles]` is preferred.
The dashboard shows each agent with its level, and events from hive's agents carry `agent` and `level`.
