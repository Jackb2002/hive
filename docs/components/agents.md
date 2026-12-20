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
| `planner` | Lead | Spec → board | Read, Grep, Glob, Write | Writes code |
| `reviewer` | Lead | Finds bugs in a diff | Read, Grep, Glob, Bash (read-only git) | Edits files |
| `implementer` | Senior | Builds one task inside its `files` globs | All | Touches files outside its globs without saying so |
| `tester` | Junior | Writes tests that try to break the code | Read, Grep, Glob, Edit, Write, Bash | Changes code that isn't a test |

Source: `agents/<name>.md`; the level is set by the `model:` line. Keep each prompt short: the job, what to read first, what "done" means, what to return.

## Per project (v1)
`hive.toml` can override levels, for example to run the implementer on `opus` for a hard project:
```toml
[agents]
implementer = "lead"
```
The dashboard shows each agent with its level, and every event carries `agent` and `level`.
