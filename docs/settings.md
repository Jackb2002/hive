# Project settings

[← plan](../PLAN.md)

Each project tailors hive to its workflow in `hive.toml`. The settings screen (v2, in the [dashboard](components/dashboard.md) and [panel](components/panel-mod.md)) is a friendly editor for the same file, so anything it can set also works by hand. Format: [config](config.md).

| Setting | Choices | `hive.toml` | Status |
|---|---|---|---|
| Checks | Format, lint and test commands; retries before the gate gives up | `[checks]` | works now |
| Serial files | Files only one task at a time may change | `project.serial_files` | works now |
| Roles in use | Switch [roles](roles.md) on or off, e.g. no Designer for a CLI | `[roles] enabled` | v0.7 |
| Level per role | Lead, Senior or Junior for each role | `[roles] <role> = "<level>"` | v0.7 |
| Stages | Skip the design step; require your approval of plans | `[workflow]` | v0.7 |
| When to involve you | Every merge, only failures, or manual checks only. With `failures` or `manual-checks`, a clean review goes straight to `done` | `[workflow] needs_you` | v0.6 |
| Parallel limit | How many task sessions run at once | `[organiser] max_children` | v0.6 |
| Session housekeeping | Naming format, archive after merge | `[organiser]` | v0.6 |

## Presets
Starter `hive.toml` files in `templates/presets/`; pick one, then adjust.

| Preset | For | In short |
|---|---|---|
| [Quick prototype](../templates/presets/prototype.toml) | Trying an idea fast | Developer and Tester only; you're involved for failures only; up to 4 in parallel |
| [Careful](../templates/presets/careful.toml) | Shared or long-lived code | Every role except Designer; you approve plans and every merge; 2 in parallel |
| [UI-heavy](../templates/presets/ui-heavy.toml) | Apps like kiln | Designer on, design review on UI tasks, manual checks on; 3 in parallel |

Settings marked v0.6 or v0.7 are documented here first so presets and the settings screen agree; hive ignores them until that version ships.
