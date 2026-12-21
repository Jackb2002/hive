# hive: master plan

[← readme](README.md)

**What:** a Claude Code plugin that turns a spec into a task board, then has agents build tasks in parallel worktrees, gated by checks you can run (tests, lint) and reviewed by a separate agent. It works with any language; checks are configured per project in `hive.toml`.

**Status:** v0 and v0.5 built; kiln is being built with them. v1 (hived) in progress: contract merged, [H0–H6](docs/v1-plan.md) next.

## Contents

| Doc | What it covers |
|---|---|
| [docs/vision.md](docs/vision.md) | Goals, principles, non-goals |
| [docs/architecture.md](docs/architecture.md) | How the pieces fit together, and the end-to-end flow |
| [docs/board-format.md](docs/board-format.md) | **Contract:** the task board file format |
| [docs/config.md](docs/config.md) | **Contract:** the `hive.toml` format |
| [docs/roles.md](docs/roles.md) | **Principle:** roles (the kind of job) and levels (how senior), and which role does which stage |
| [docs/settings.md](docs/settings.md) | Project settings and presets (Quick prototype, Careful, UI-heavy); the v2 settings screen edits these |
| [docs/components/skills.md](docs/components/skills.md) | `/hive:plan`, `/hive:build`, `/hive:review`, `/hive:status` |
| [docs/components/agents.md](docs/components/agents.md) | The four agents that exist today and their levels |
| [docs/components/hooks.md](docs/components/hooks.md) | Quality gates: after each edit, and before an agent stops |
| [docs/components/roundup.md](docs/components/roundup.md) | `/hive:roundup`: a generated summary of where a project stands, plus open questions |
| [docs/components/handover.md](docs/components/handover.md) | `/hive:handover`: a brief to paste into a new session |
| [docs/components/organiser.md](docs/components/organiser.md) | Draft: one organiser session owns the board, starts child sessions, queues what needs you and owns merge order |
| [docs/stages.md](docs/stages.md) | **Contract:** the stages every task moves through |
| [docs/events.md](docs/events.md) | **Contract:** the event format the live dashboard is built from |
| [docs/components/hived.md](docs/components/hived.md) | v1: `hived`, the Rust server holding the shared board and events |
| [docs/hived-contract.md](docs/hived-contract.md) | **Contract:** hived's schema, MCP tools, HTTP routes and stage moves |
| [docs/v1-plan.md](docs/v1-plan.md) | v1 build tasks H0–H6 |
| [docs/components/dashboard.md](docs/components/dashboard.md) | v1: live dashboard per project: stages, agents, levels, what needs you |
| [docs/components/panel-mod.md](docs/components/panel-mod.md) | Panel beside the chat in the desktop app: board and status line (v0), live from hived (v1), actions (v2) |
| [docs/v1.1-plan.md](docs/v1.1-plan.md) | v1.1: board sync, `tick`, sessions on claims, skills moving stages (V1–V3) |
| [docs/v2-plan.md](docs/v2-plan.md) | v2: run it from the app; includes the organiser and roles (R0, W1–W6) |
| [docs/roadmap.md](docs/roadmap.md) | Milestones v0 → v3 |
| [docs/rules.md](docs/rules.md) | Rules for developing hive itself |
| [docs/install.md](docs/install.md) | Loading the plugin locally |
| [docs/lessons.md](docs/lessons.md) | Log of what went wrong and how hive changed |
| [docs/dogfooding.md](docs/dogfooding.md) | How hive is developed by building kiln and itself |

## Plugin layout

```
hive/
├── .claude-plugin/   plugin.json, marketplace.json
├── agents/           planner, implementer, reviewer, tester
├── skills/           plan, build, review, status, roundup, ask, handover
├── hooks/hooks.json  wires up the scripts below
├── scripts/          post-edit.sh, gate.sh, lifecycle.sh (session/agent events),
│                     events.sh (event helper), event.sh (events from skills), lib.sh
├── templates/        hive.toml and board starter files
├── mod/hive-panel/   the panel beside the chat (a second plugin)
├── hive.toml         hive's own checks, so hive builds itself
└── hived/            (v1) Rust server: shared board, events, dashboard
```
