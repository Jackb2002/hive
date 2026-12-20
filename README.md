# hive

A software factory for Claude Code. hive turns a project's spec into a task board, then has agents at different levels (Lead, Senior, Junior) build tasks in parallel git worktrees. Every task is blocked by the project's own checks (lint and tests) until they pass, then reviewed by separate agents before you merge. A live dashboard (planned) shows which agent has which task and what needs you.

Commands: `/hive:plan`, `/hive:build T<n>`, `/hive:review`, `/hive:status`, `/hive:roundup`, `/hive:ask`, `/hive:handover`. Each project needs a `hive.toml`; see `templates/`.

See [PLAN.md](PLAN.md) for the plan and docs.
