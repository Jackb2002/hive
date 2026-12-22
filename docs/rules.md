# Rules for developing hive

[← plan](../PLAN.md)

1. The contracts ([stages](stages.md), [events](events.md), [board format](board-format.md), [config](config.md), [hived contract](hived-contract.md)) change only together with every skill, script and hived code that reads them.
2. Nothing Rust-specific or kiln-specific goes in hive. If it's needed, it becomes a `hive.toml` setting.
3. Every change made because of a failure gets a [lessons](lessons.md) entry.
4. Keep agent and skill prompts short. When one grows, move the detail into a doc and link it.
5. Scripts must be safe in projects without `hive.toml`: exit 0 and do nothing.
