# hive

A software factory for Claude Code. hive turns a project's spec into a task board (held by its daemon, `hived`), then has agents at different levels (Lead, Senior, Junior) build tasks in parallel git worktrees. Every task is blocked by the project's own checks (lint and tests) until they pass, then reviewed by separate agents before you merge. A live dashboard shows which agent has which task and what needs you.

Commands: `/hive:plan`, `/hive:build T<n>`, `/hive:review`, `/hive:status`, `/hive:roundup`, `/hive:ask`, `/hive:handover`. Each project needs a `hive.toml`; see `templates/`.

## Install

hive is a local marketplace. Replace `<path-to-hive>` with the path to this folder. Run these in a terminal, from the project folder you want hive in (`--scope local` turns it on only there; use `--scope user` for everywhere):

```bash
claude plugin marketplace add <path-to-hive> --scope local
claude plugin install hive@hive-local --scope local
claude plugin install hive-panel@hive-local --scope local
```

Inside a Claude Code session, the same steps are `/plugin marketplace add <path-to-hive>` and `/plugin install hive@hive-local` (and `/plugin install hive-panel@hive-local`).

The `hive` plugin needs the `hived` binary: the board lives only in hived, and without it the commands stop. The `hive-panel` plugin needs a hived with the v2 write routes. See [docs/install.md](docs/install.md) for the details and checks.

See [PLAN.md](PLAN.md) for the plan and docs.
