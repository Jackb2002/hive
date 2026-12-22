# Dogfooding: hive builds kiln, and itself

[← plan](../PLAN.md)

hive is developed by using it. Its first real project is [kiln](https://github.com/Jackb2002/kiln), a suite of macOS utilities in Rust. hive also builds itself, from its own board in hived (project `hive`).

## The loop

1. Use hive to plan and build part of kiln (or of hive).
2. Watch where it goes wrong: clashes, vague tasks, missed bugs, gates that are too weak or too strict.
3. Fix **hive** (a skill, agent, hook or format), not just the project's code.
4. Add an entry to [lessons.md](lessons.md).
5. Repeat.

When kiln's sessions hit a problem with hive, they record it with `/hive:ask` tagged `about: hive`, and the hive organiser answers it.

## Working in parallel

- Lock the shared interfaces (kiln's `kiln-core`, hive's [contracts](../PLAN.md#contents)) **before** splitting work across sessions.
- One session per task, each in its own worktree. By default, two sessions don't edit the same files: hived refuses a claim whose `files` overlap a task already being built. With `[organiser] overlap = "rebase"` they may, and each branch is rebased at merge ([overlapping tasks](components/organiser.md#overlapping-tasks)).
- Changes to a shared interface go through one session only; the others wait.
- Merge one branch at a time and run the full checks after each merge.

## Still open

- **How many parallel sessions the Max plan sustains.** `[organiser] max_children` sets the limit (2 if unset). Up to seven children were allowed at once on 2026-12-21 (`max_children = 7`); hive's own `hive.toml` now sets 4. Several test runs together slow the machine. Since T20 the stop gates take turns (`[checks] max_parallel`), and T14 added the pause switch. Record limits hit in [lessons.md](lessons.md).
