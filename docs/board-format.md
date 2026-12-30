# Contract: the board and its export format

[← plan](../PLAN.md)

The board (tasks and the project's rules) lives in [hived](components/hived.md)'s database ([contract](hived-contract.md#the-board-lives-in-hived-t24)). Sessions read and change it only through hive's [MCP tools](hived-contract.md#mcp-tools) (`list_tasks`, `add_task`, `edit_task`, `remove_task`, `get_rules`, `set_rules`, …); the [dashboard](components/dashboard.md) through its HTTP routes. There is no board file in the repo.

This page documents the board's fields and rules, and the Markdown that `hived export <project>` prints for reading or pasting. Nothing writes that Markdown into the repo, and the planner doesn't write it. hived reads this format once, to import an old `.hive/board.md` (then renamed `.hive/board.md.imported`). **Changing the fields or the format is a breaking change:** update every skill and hived at the same time.

## Export format

```markdown
# Board: <project>

<intro>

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
| id | `T<n>`, given out by hived when the task is added (`add_task`); never chosen by the caller |
| title | One short imperative line |
| `status` | A [stage](stages.md): `backlog` · `spec` · `planned` · `building` · `verifying` · `review` · `needs-you` · `done` · `blocked`. A new task starts in `backlog`, `spec` or `planned` (the default); after that it moves only through `claim_task`, `move_task` and `release_task` |
| `depends` | `none`, or task ids separated by commas (`T1, T2`). They must be on the board and may not make a cycle |
| `owner` | `none`, or the branch of the task's open claim |
| `role` | Optional: `product` · `architect` · `designer` · `developer` · `tester` · `reviewer` · `analyst` · `writer` ([roles](roles.md)). Left out means `developer`; an unknown role is an error |
| `files` | glob patterns of files this task may touch, separated by commas; a comma inside `{…}` belongs to the pattern (`src/{a,b}.rs`). Tasks that could be ready at the same time must not overlap, unless the project sets `[organiser] overlap = "rebase"` ([overlapping tasks](components/organiser.md#overlapping-tasks)) |
| `spec` | link to the doc section describing the work, on one line |
| `done-when` | checklist that can be checked objectively; the gates cover tests and lint on top. An item starting with `Manual check:` needs a person: see [manual items](#manual-items). Items are ticked only through `tick` |
| `risk` | `low`, `medium`, `high`, or none. hive rates it, through `add_task`, `edit_task` or the organiser's `decide` tool; you can set it on the dashboard. It decides what [conveyor mode](components/organiser.md#conveyor-mode) (off by default) runs unasked. `hived export` leaves it out ([rules](hived-contract.md#conveyor-risk-and-decisions)) |

## Board rules
The project's rules (`get_rules`, `set_rules`; `## Rules` in the export): one-line rules every task must follow, written once instead of in each task's done-when. The planner sets them; the implementer and reviewer read them as part of every task. The intro is free text shown above them; it can't contain a line that reads as a board heading (`# Board:`, `## Rules`, `## T<n>: …`).

## Manual items
The gate can only check what tests and lint can. Anything else (a click, a hotkey in another app, a permission prompt) is a done-when item starting with `Manual check:`. A task with unticked manual items goes to `needs-you` after the gate passes, not to `review`; a person ticks them, then it moves on.

## Rules
The planner plans by these; hived enforces ids, readiness and serial files. By default, hived refuses a claim whose `files` overlap a task in progress. With `[organiser] overlap = "rebase"`, overlapping tasks may run together and `/hive:merge` rebases each one ([overlapping tasks](components/organiser.md#overlapping-tasks)).
- Task ids are never reused: a removed task's id is never given out again.
- A task is only ready when every task in `depends` is `done`.
- A task in contract phase (shared interfaces) has no siblings in parallel.
- **Overlap** only matters between tasks that could be ready together: two tasks where neither depends on the other, directly or through other tasks. Tasks already ordered by `depends` may touch the same files.
- **Serial files** (`project.serial_files` in [hive.toml](config.md), such as lock files): every task that touches one must be ordered by `depends` after every other task that touches it. Usually the planner gathers those changes into one early task. hived never lets two serial-file tasks run at once, whatever the overlap setting.
