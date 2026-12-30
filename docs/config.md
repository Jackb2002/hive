# Contract: `hive.toml`

[← plan](../PLAN.md)

Lives in the project root. The gate scripts read it; a project without one is left alone by hive's hooks.

```toml
[project]
name = "kiln"
spec = "PLAN.md"          # entry point the planner reads
serial_files = "Cargo.toml, Cargo.lock"   # changes to these must never run in parallel

[checks]
on_edit = "cargo fmt --all"
on_stop = "cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace"
max_stop_retries = 3
max_parallel = 1

[organiser]
max_children = 2
archive_after_merge = "yes"
overlap = "refuse"
conveyor = "off"
autonomy = "careful"
push_after_merge = "no"

[workflow]
needs_you = "every-merge"
approve_plans = "no"

[roles]
enabled = "product, architect, designer, developer, tester, reviewer, analyst, writer"
```

Per-project choices and presets are described in [settings](settings.md).

| Key | Meaning |
|---|---|
| `project.spec` | Master doc the planner starts from |
| `project.serial_files` | Comma-separated paths that only one task at a time may change, usually dependency manifests and lock files (`package.json, package-lock.json`, `pyproject.toml, uv.lock`). The planner orders tasks that touch them ([board rules](board-format.md#rules)) |
| `checks.on_edit` | Runs after every file edit. Should be fast (formatting) |
| `checks.on_stop` | Must pass before an agent can finish. Lint and tests |
| `checks.max_stop_retries` | How many times the stop gate blocks before letting the agent stop and report failure |
| `organiser.max_children` | How many task sessions the organiser runs at once; 2 if unset. Set it: while it is missing, the dashboard's settings screen shows 3 |
| `organiser.archive_after_merge` | `"yes"` archives a merged task's session without asking; `"no"` asks first. Set it: while it is missing, `/hive:organise` takes it as yes, but `/hive:merge` run by itself asks, and the settings screen shows no |
| `organiser.overlap` | `"rebase"` lets tasks whose `files` meet run at once, rebased at merge; anything else, or unset, means `"refuse"`. Serial files run alone under both, also while the task holding them waits in `needs-you` or `blocked`. Read from the main checkout's file ([overlapping tasks](components/organiser.md#overlapping-tasks)) |
| `organiser.conveyor` | `"on"` lets the organiser start, merge and archive the tasks `autonomy` allows without asking; anything else, or unset, means off. Read from the main checkout's file ([conveyor mode](components/organiser.md#conveyor-mode)) |
| `organiser.autonomy` | How much risk runs unasked with conveyor on: `"careful"` low, `"balanced"` low and medium, `"hands-off"` every level; anything else, or unset, means `"careful"`. Some things [always ask](components/organiser.md#what-always-asks). Yours to choose: no session changes it. Read from the main checkout's file. Does nothing without conveyor |
| `organiser.push_after_merge` | `"yes"` lets conveyor push the default branch to its upstream after a merge whose checks passed; anything else, or unset, means it never pushes. Does nothing without conveyor |
| `workflow.needs_you` | `"every-merge"` (default): you approve each merge. `"failures"` or `"manual-checks"`: clean reviews merge without your approval ([settings](settings.md)) |
| `workflow.approve_plans` | `"yes"`: new tasks wait in `spec` for your approval. Anything else, or unset: no |
| `workflow.design_review` | `"ui-tasks"`: `/hive:build` runs the Designer before a UI task is built and to check its result. Unset: no ([roles](roles.md)) |
| `roles.enabled` | Comma-separated roles in use. Unset means all eight ([roles](roles.md)) |
| `roles.<role>` | `"lead"`, `"senior"` or `"junior"`: the level that role's agent runs at. Unset: the role's default ([roles](roles.md)) |
| `checks.max_parallel` | How many stop gates may run `on_stop` at once, across every project on the machine; 1 if unset, or not a whole number from 1. A waiting gate goes by its own project's value ([one gate at a time](components/hooks.md#one-gate-at-a-time)) |

The scripts read values with a simple line parser: keep each value on one line, in double quotes (numbers without quotes), under a plain `[section]` header. hived reads past a UTF-8 byte order mark, and also takes `serial_files` as a one-line array of strings.
