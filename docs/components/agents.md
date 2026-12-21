# Agents and levels

[← plan](../../PLAN.md)

The full model of roles and levels, including the roles coming in v0.7 (Product, Designer, Analyst, Writer), is in [roles](../roles.md). This page covers the four agents that exist today: `planner` is the Architect's planning job, `implementer` the Developer.

## Levels
The level sets the model and what an agent is trusted to do.

| Level | Model | Allowed to |
|---|---|---|
| **Lead** | `opus` | Plan, change contracts, approve plans for you to sign off, review |
| **Senior** | `sonnet` | Build tasks inside their `files` limits |
| **Junior** | `haiku` | Tests, docs and formatting only |

## Roles
| Agent | Level | Job | Tools | Never |
|---|---|---|---|---|
| `planner` | Lead | Spec → board (`add_task`, `edit_task`, `remove_task`, `set_rules`) | Read, Grep, Glob, hive's board tools (`list_tasks`, `get_rules` and those four) | Writes code or files |
| `reviewer` | Lead | Finds bugs in a diff | Read, Grep, Glob, Bash (read-only git) | Edits files |
| `implementer` | Senior | Builds one task inside its `files` globs | All | Touches files outside its globs without saying so |
| `tester` | Junior | Writes tests that try to break the code | Read, Grep, Glob, Edit, Write, Bash | Changes code that isn't a test |
| `product` | Lead | Direction, scope, what done means | Read, Grep, Glob, Write, Edit | Writes code or picks libraries |
| `designer` | Senior | UI design, mock-ups, checks built UI against the design | Read, Grep, Glob, Write, Edit, Bash, browser tools | Writes production code |
| `analyst` | Junior | Benchmarks and measurements | Read, Grep, Glob, Bash | Edits the repo or decides direction |
| `writer` | Junior | Docs, READMEs, release notes | Read, Grep, Glob, Write, Edit, Bash (to run what its done-when names) | Changes behaviour |

Each agent plays one [role](../roles.md); `planner` is the Architect and `implementer` the Developer. A task's `role:` picks the agent, and `[roles] <role>` in `hive.toml` sets its level.

Source: `agents/<name>.md`; the level is set by the `model:` line. Keep each prompt short: the job, what to read first, what "done" means, what to return.

## Per project (v1; v2 prefers `[roles]`)
`hive.toml` can override levels, for example to run the implementer on `opus` for a hard project:
```toml
[agents]
implementer = "lead"
```
The dashboard shows each agent with its level, and every event carries `agent` and `level`.
