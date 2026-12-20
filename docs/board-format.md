# Contract: task board format

[← plan](../PLAN.md)

File: `.hive/board.md` in the project root. Written by the planner; read by every skill. **Changing this format is a breaking change:** update every skill and hived at the same time.

## Format

```markdown
# Board: <project>

## Rules
- Only T4 may change `Cargo.toml` or `Cargo.lock`.

## T1: <short imperative title>
- status: planned
- depends: none
- owner: none
- files: crates/kiln-core/**
- spec: docs/specs/core.md#tool-trait
- done-when:
  - [ ] `Tool` trait compiles with the methods in the spec
  - [ ] unit test registers a dummy tool
  - [ ] Manual check: the app's menu lists the dummy tool
```

## Fields

| Field | Values |
|---|---|
| `status` | A [stage](stages.md): `planned` · `building` · `verifying` · `review` · `needs-you` · `done` · `blocked` |
| `depends` | `none`, or task ids separated by commas (`T1, T2`) |
| `owner` | `none`, or the branch name working on it |
| `role` | Optional: `product` · `architect` · `designer` · `developer` · `tester` · `reviewer` · `analyst` · `writer` ([roles](roles.md)). Left out means `developer`; an unknown role is an error |
| `files` | glob patterns of files this task may touch. Tasks that could be ready at the same time must not overlap (see rules) |
| `spec` | link to the doc section describing the work |
| `done-when` | checklist that can be checked objectively; the gates cover tests and lint on top. An item starting with `Manual check:` needs a person: see [manual items](#manual-items) |

## Board rules section
Optional `## Rules` list right after the title: rules every task must follow, written once instead of in each task's done-when. The planner writes it; the implementer and reviewer read it as part of every task.

## Manual items
The gate can only check what tests and lint can. Anything else (a click, a hotkey in another app, a permission prompt) is a done-when item starting with `Manual check:`. A task with unticked manual items goes to `needs-you` after the gate passes, not to `review`; a person ticks them, then it moves on.

## Rules
- Task ids are never reused.
- A task is only ready when every task in `depends` is `done`.
- A task in contract phase (shared interfaces) has no siblings in parallel.
- **Overlap** only matters between tasks that could be ready together: two tasks where neither depends on the other, directly or through other tasks. Tasks already ordered by `depends` may touch the same files.
- **Serial files** (`project.serial_files` in [hive.toml](config.md), such as lock files): every task that touches one must be ordered by `depends` after every other task that touches it. Usually the planner gathers those changes into one early task.
