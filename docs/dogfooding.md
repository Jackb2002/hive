# Dogfooding: hive builds kiln, and itself

[← plan](../PLAN.md)

hive is developed by using it. Its first real project is [kiln](https://github.com/Jackb2002/kiln), a suite of macOS utilities in Rust. Since v1, hive also builds itself, with its own board in hived (project `hive`).

## The loop

1. Use hive to plan and build part of kiln (or of hive).
2. Watch where it goes wrong: clashes, vague tasks, missed bugs, gates that are too weak or too strict.
3. Fix **hive** (a skill, agent, hook or format), not just the project's code.
4. Add an entry to [lessons.md](lessons.md).
5. Repeat.

When kiln's sessions hit a problem with hive, they record it with `/hive:ask` tagged `about: hive`, and the hive organiser answers it.

## Working in parallel

- Lock the shared interfaces (kiln's `kiln-core`, hive's [contracts](../PLAN.md#contents)) **before** splitting work across sessions.
- One session per task, each in its own worktree. Two sessions never edit the same files: hived refuses a claim whose `files` overlap a task already being built.
- Changes to a shared interface go through one session only; the others wait.
- Merge one branch at a time and run the full checks after each merge.

## Folder layout

Both repos sit side by side in one folder, which is how the docs' local paths assume them:

```
hive-kiln/
├── hive/   ← this repo
└── kiln/   ← github.com/Jackb2002/kiln
```

## Still open

- **How many parallel sessions the Max plan sustains.** Up to seven children have run at once (`[organiser] max_children = 7`), but the laptop slows under several test runs together; that is what the pause switch (T14) is for. Record limits hit in [lessons.md](lessons.md).
