# hive: master plan

[← readme](README.md)

**What:** a Claude Code plugin that turns a spec into a task board, then has agents build tasks in parallel worktrees, gated by checks you can run (tests, lint) and reviewed by a separate agent. It works with any language; checks are configured per project in `hive.toml`.

**Status (2026-12-30):** v0 to v2 are built, and hive builds itself from its own board in hived. Since T32, the board also finished T21 conveyor mode for the organiser, T22 children asking for more files, T23 the timeline on the dashboard, T26 a start from the dashboard pressed once in the panel, T40 stopping and settling a wrong design first, T37 risk and autonomy, T42 a lighter process for low risk, T45 the Autonomous preset, T46 the shared hived design (design only), T47 needs-you cards that fit their content, T50 faster checks and T54 a new hived that keeps asking while the old one hands over. Left on the board: T29 checking macOS, Linux and a new Windows session; T39 and T41 learning from how runs go (where problems are found, hive measuring itself); T48 the organiser diagnosing a check that keeps failing; T49 keeping briefs, reports and reviews (built, waiting for approval to merge); T51 testing finished tasks together; T52 a Claude Project as organiser; T53 sign-in to a hosted hived. In backlog: T36 manual checks after the merge, T38 agent level and effort per task. Then v3: a second project in another language. `/hive:status` has the live state.

Not proven yet: the current version has only been run on Windows, and nothing records v2's "done when" as met ([roadmap](docs/roadmap.md)).

## Contents

| Doc | What it covers |
|---|---|
| [docs/vision.md](docs/vision.md) | Goals, principles and non-goals |
| [docs/architecture.md](docs/architecture.md) | The pieces, the end-to-end flow, and the v0 problem that hived fixed |
| [docs/board-format.md](docs/board-format.md) | **Contract:** the board's fields and rules, and the Markdown `hived export` prints |
| [docs/config.md](docs/config.md) | **Contract:** the `hive.toml` format |
| [docs/roles.md](docs/roles.md) | **Principle:** roles (the kind of job) and levels (how senior), and which role does which stage |
| [docs/settings.md](docs/settings.md) | Project settings and presets (prototype, careful, ui-heavy, autonomous); the dashboard's settings screen edits these |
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
| [docs/shared-hived.md](docs/shared-hived.md) | Design, not built: one hosted hived shared by several machines and accounts |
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
