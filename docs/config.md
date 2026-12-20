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
```

Per-project choices and presets are described in [settings](settings.md).

| Key | Meaning |
|---|---|
| `project.spec` | Master doc the planner starts from |
| `project.serial_files` | Comma-separated paths that only one task at a time may change, usually dependency manifests and lock files (`package.json, package-lock.json`, `pyproject.toml, uv.lock`). The planner orders tasks that touch them ([board rules](board-format.md#rules)) |
| `checks.on_edit` | Runs after every file edit. Should be fast (formatting) |
| `checks.on_stop` | Must pass before an agent can finish. Lint and tests |
| `checks.max_stop_retries` | How many times the stop gate blocks before letting the agent stop and report failure |

The scripts read values with a simple line parser: keep each value on one line, in double quotes (numbers without quotes).
