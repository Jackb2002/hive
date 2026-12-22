# Project settings

[← plan](../PLAN.md)

Each project tailors hive to its workflow in `hive.toml`. The settings screen (v2, in the [dashboard](components/dashboard.md) and [panel](components/panel-mod.md)) is a friendly editor for the same file, so anything it can set also works by hand. Format: [config](config.md).

| Setting | Choices | `hive.toml` | Status |
|---|---|---|---|
| Checks | Format, lint and test commands; retries before the gate gives up | `[checks]` | works now |
| Serial files | Files only one task at a time may change, under either overlap setting; a claimed task waiting on you still holds them | `project.serial_files` | works now |
| Roles in use | Switch [roles](roles.md) on or off, e.g. no Designer for a CLI | `[roles] enabled` | works (v2) |
| Level per role | Lead, Senior or Junior for each role | `[roles] <role> = "<level>"` | works (v2) |
| Stages | Skip the design step; require your approval of plans | `[workflow]` | works (v2) |
| When to involve you | Every merge, only failures, or manual checks only. With `failures` or `manual-checks`, `/hive:merge` merges clean reviews without waiting for your approval | `[workflow] needs_you` | works (v2) |
| Parallel limit | How many task sessions run at once | `[organiser] max_children` | works (v2) |
| Overlapping tasks | Refuse (default): tasks that share files run one after another. Rebase: they run at once and are rebased at merge ([how](components/organiser.md#overlapping-tasks)) | `[organiser] overlap` | works (v2) |
| Conveyor | Off (default): the organiser asks before it starts or merges. On: tasks go from planned to merged and archived without asking, as far as the next setting allows ([how](components/organiser.md#conveyor-mode)). No preset turns it on | `[organiser] conveyor` | works (v2) |
| How much runs unasked | Careful (default): only low-risk tasks. Balanced: low and medium. Hands-off: every level. hive rates each task itself; you only pick this. Whatever you pick, it [always asks](components/organiser.md#what-always-asks) about possible data loss, money, publishing, security and its own rules, checks it can't fix and unclear specs. Only used by conveyor; no preset changes it | `[organiser] autonomy` | works (v2) |
| Push after merge | No (default), or yes: conveyor pushes the default branch after each merge | `[organiser] push_after_merge` | works (v2) |
| Session housekeeping | Naming format, archive after merge | `[organiser]` | works (v2) |

## Presets
Starter `hive.toml` files in `templates/presets/`; pick one, then adjust.

| Preset | For | In short |
|---|---|---|
| [Quick prototype](../templates/presets/prototype.toml) | Trying an idea fast | Developer and Tester only; you're involved for failures only; up to 4 in parallel |
| [Careful](../templates/presets/careful.toml) | Shared or long-lived code | Every role except Designer; you approve plans and every merge; 2 in parallel |
| [UI-heavy](../templates/presets/ui-heavy.toml) | Apps like kiln | Designer on, design review on UI tasks, manual checks on; 3 in parallel |

All of these can be edited on the dashboard's settings screen (v2), which also applies presets. With `approve_plans = "yes"`, a new plan waits in `spec` for your yes, under every autonomy setting. So does an idea hive worked out for you; one you added straight to `planned` stays there, and hive asks before it starts it.
