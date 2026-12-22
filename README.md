# hive

A software factory for Claude Code. hive turns a project's spec into a task board, held by its server `hived`. Agents at different levels (Lead, Senior, Junior) then build tasks in parallel git worktrees. Each task must pass the project's own checks (lint and tests), then a review by separate agents, before you merge. A live dashboard shows which agent has which task and what needs you.

**Status:** v0 to v2 are built, and hive builds itself from its own board. The current version has only been run on Windows; macOS and Linux are still to be checked. See [PLAN.md](PLAN.md).

## Commands

Run these in a Claude Code session in the project. Each project needs a `hive.toml`; see `templates/`.

| Command | What it does |
|---|---|
| `/hive:plan` | Turns the project's spec into tasks on the board, with the planner agent |
| `/hive:build [T<n>]` | Builds one task in its own worktree, with the agent for its role. With no id, claims the next ready task |
| `/hive:review` | Runs the reviewer and tester agents on the branch, then offers fixes |
| `/hive:merge [T<n>]` | Merges finished task branches into main, one at a time, and reruns the checks. Never pushes |
| `/hive:organise` | Runs the project from one session. Forms: `start T3 T5`, `report`, `merge [T3]` |
| `/hive:status` | Shows what's ready, in progress, blocked, and needs you |
| `/hive:roundup` | Writes `ROUNDUP.md`: where the project stands, open questions, next step |
| `/hive:ask <question>` | Records a question in hived. It shows in the roundup and the dashboard |
| `/hive:handover [T<n> or focus]` | Writes a brief for a new session: a child brief for a task, or a session handover |
| `/hive:retro [start date]` | Writes a retro of a run from its events, and proposes lessons |
| `/hive:pause` | Turns this project's checks off |
| `/hive:resume` | Turns this project's checks back on |

## What it does today

- **Parallel worktrees.** Each task builds in its own git worktree and branch. hived keeps the board, so every session sees who has which task. By default, two tasks that touch the same files don't run at once.
- **Checks gate.** When a session tries to stop, the project's checks run. If they fail, the errors go back to the agent.
- **Review and merge.** Clean reviews go to `needs-you`. You approve the merge, or a project can let clean reviews merge without approval.
- **Organiser.** One session starts a child session per ready task, tracks what needs you, and merges in order ([organiser](docs/components/organiser.md)).
- **Dashboard.** A live board, the needs-you list, the event log and settings, served by hived on `http://127.0.0.1:7473`.
- **Panel.** The `hive-panel` plugin shows the board beside the chat in the Claude desktop app, with buttons for the actions you take.

## Install

hive is a local marketplace. Replace `<path-to-hive>` with the path to this folder. Build `hived` first, then run the plugin lines from the project folder you want hive in:

```bash
cargo install --path <path-to-hive>/hived
claude plugin marketplace add <path-to-hive> --scope local
claude plugin install hive@hive-local --scope local
claude plugin install hive-panel@hive-local --scope local
```

`--scope local` turns hive on only in that project; use `--scope user` for everywhere. The `hive-panel` line is optional.

Inside a Claude Code session, the marketplace and plugin steps are `/plugin marketplace add <path-to-hive>` and `/plugin install hive@hive-local` (and `/plugin install hive-panel@hive-local`).

The `hive` plugin needs `hived`: the board lives only in hived, and without it the commands stop. The `hive-panel` plugin needs a current hived too. See [docs/install.md](docs/install.md) for each system, the checks, and how to update hived.

See [PLAN.md](PLAN.md) for the plan and the docs.
