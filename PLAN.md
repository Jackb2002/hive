# hive: master plan

[← readme](README.md)

**What:** a Claude Code plugin that turns a spec into a task board, then has agents build tasks in parallel worktrees, gated by checks you can run (tests, lint) and reviewed by a separate agent. It works with any language; checks are configured per project in `hive.toml`.

**Status (2026-12-22):** v0 to v2 are built, and hive now builds itself from its own board in hived. Left on the board: T21 conveyor mode for the organiser (in progress); then T22 children asking for more files, T23 replaying a run on the dashboard, T26 the panel starting children itself, T27 a migration race when several hived start at once, T29 checking macOS, Linux and a new Windows session, T30 events from projects with accents or quotes in their name, T31 faster renumbering tests. After that, v3: a second project in another language. `/hive:status` has the live state.

Not proven yet: the current version has only been run on Windows, and nothing records v2's "done when" as met ([roadmap](docs/roadmap.md)).

## Contents

| Doc | What it covers |
|---|---|
| [docs/vision.md](docs/vision.md) | Goals, principles and non-goals |
| [docs/architecture.md](docs/architecture.md) | The pieces, the end-to-end flow, and the v0 problem that hived fixed |
| [docs/board-format.md](docs/board-format.md) | **Contract:** the board's fields and rules, and the Markdown `hived export` prints |
| [docs/config.md](docs/config.md) | **Contract:** the `hive.toml` format |
| [docs/roles.md](docs/roles.md) | **Principle:** roles (the kind of job) and levels (how senior), and which role does which stage |
| [docs/settings.md](docs/settings.md) | Project settings and presets (prototype, careful, ui-heavy); the dashboard's settings screen edits these |
| [docs/components/skills.md](docs/components/skills.md) | Every `/hive:` command, and the rule that hive needs hived |
| [docs/components/agents.md](docs/components/agents.md) | The eight agents, one per role, and their levels |
| [docs/components/hooks.md](docs/components/hooks.md) | Quality gates after each edit and before a stop; the gate queue and pause |
| [docs/components/roundup.md](docs/components/roundup.md) | `/hive:roundup`: a generated summary of a project, and the questions in hived |
| [docs/components/handover.md](docs/components/handover.md) | `/hive:handover`: child briefs for the organiser, and session handovers |
| [docs/components/organiser.md](docs/components/organiser.md) | The organiser (built in v2): one session starts children, queues what needs you, and merges in order |
| [docs/stages.md](docs/stages.md) | **Contract:** the stages every task moves through |
| [docs/events.md](docs/events.md) | **Contract:** the event format the log and dashboard are built from |
| [docs/components/hived.md](docs/components/hived.md) | `hived`, the Rust server that holds the board and the events |
| [docs/hived-contract.md](docs/hived-contract.md) | **Contract:** hived's schema, MCP tools, HTTP routes and stage moves |
| [docs/components/dashboard.md](docs/components/dashboard.md) | The live dashboard that hived serves: board, needs you, agents, event log, settings |
| [docs/components/panel-mod.md](docs/components/panel-mod.md) | The panel beside the chat in the desktop app: the board and actions, live from hived |
| [docs/research/desktop-app.md](docs/research/desktop-app.md) | Research from 2026-12-20: how much of hive can live in the desktop app |
| [docs/research/mod-capabilities.md](docs/research/mod-capabilities.md) | Research: what a desktop-app mod can do, and what was proven |
| [docs/research/w3-brief.md](docs/research/w3-brief.md) | The brief the v2 panel was built from |
| [docs/retros/kiln-m2.md](docs/retros/kiln-m2.md) | Retro of kiln's M2 run: six sessions on separate tasks, and where the time went |
| [docs/v1-plan.md](docs/v1-plan.md) | v1 build tasks H0–H6 (built; kept as history) |
| [docs/v1.1-plan.md](docs/v1.1-plan.md) | v1.1 follow-ups F1–F6 (built; kept as history) |
| [docs/v2-plan.md](docs/v2-plan.md) | v2 build tasks: the app, the organiser and roles (built; kept as history) |
| [docs/roadmap.md](docs/roadmap.md) | Milestones v0 to v3, and their status |
| [docs/rules.md](docs/rules.md) | Rules for developing hive itself |
| [docs/install.md](docs/install.md) | Installing hive and hived on each system, and updating hived |
| [docs/lessons.md](docs/lessons.md) | Log of what went wrong and how hive changed |
| [docs/dogfooding.md](docs/dogfooding.md) | How hive is developed by building kiln and itself |

## Plugin layout

```
hive/
├── .claude-plugin/   plugin.json (the hive plugin and its MCP server), marketplace.json (hive-local: hive and hive-panel)
├── agents/           eight agents, one per role: planner, product, implementer, designer, tester, reviewer, analyst, writer
├── skills/           twelve skills: plan, build, review, merge, organise, status, roundup, ask, handover, retro, pause, resume
├── hooks/hooks.json  wires the six hook events to the scripts below
├── scripts/          post-edit.sh, gate.sh, lifecycle.sh (session and agent events), pause.sh,
│                     events.sh (event helper), event.sh (events from skills), lib.sh,
│                     and test-*.sh with testlib.sh
├── templates/        hive.toml and presets/
├── mod/hive-panel/   the panel beside the chat (a second plugin)
├── hived/            the Rust server: board, events, gate queue, dashboard
├── hive.toml         hive's own checks, so hive builds itself
├── docs/             this documentation
└── .github/workflows/checks.yml   the checks on three systems, started by hand
```
