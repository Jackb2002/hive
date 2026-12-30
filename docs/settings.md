# Project settings

[← plan](../PLAN.md)

Each project tailors hive to its workflow in `hive.toml`. The settings screen (v2, in the [dashboard](components/dashboard.md)) is a friendly editor for the same file, so anything it can set also works by hand. Format: [config](config.md).

| Setting | Choices | `hive.toml` | Status |
|---|---|---|---|
| Checks | Format, lint and test commands; retries before the gate gives up | `[checks]` | works now |
| Serial files | Files only one task at a time may change, under either overlap setting; a claimed task waiting on you still holds them | `project.serial_files` | works now |
| Roles in use | Switch [roles](roles.md) on or off, e.g. no Designer for a CLI | `[roles] enabled` | works (v2) |
| Level per role | Lead, Senior or Junior for each role | `[roles] <role> = "<level>"` | works (v2) |
| Stages | `approve_plans = "yes"` is enforced: new plans wait in `spec` for your approval. `/hive:plan` writes new tasks there, and hived refuses to claim a task in `spec` (`not ready`). You move it to `planned` in chat, or with Approve plan on the dashboard. hived itself doesn't stop a move from `spec` to `planned`. `design_review = "ui-tasks"` turns the Designer's step on for UI tasks; it is off unless set | `[workflow] approve_plans`, `design_review` | works (v2) |
| When to involve you | Every merge, only failures, or manual checks only. With `failures` or `manual-checks`, `/hive:merge` merges clean reviews without waiting for your approval | `[workflow] needs_you` | works (v2) |
| Parallel limit | How many task sessions run at once: 2 if unset, though the settings screen then shows 3 | `[organiser] max_children` | works (v2) |
| Overlapping tasks | Refuse (default): tasks that share files run one after another. Rebase: they run at once and are rebased at merge ([how](components/organiser.md#overlapping-tasks)) | `[organiser] overlap` | works (v2) |
| Conveyor | Off (default): the organiser asks before it starts or merges. On: tasks go from planned to merged and archived without asking, as far as the next setting allows ([how](components/organiser.md#conveyor-mode)). Only the Autonomous preset turns it on; the other presets turn it off | `[organiser] conveyor` | works (v2) |
| How much runs unasked | Careful (default): only low-risk tasks. Balanced: low and medium. Hands-off: every level. hive rates each task itself; you only pick this. Whatever you pick, it [always asks](components/organiser.md#what-always-asks) about possible data loss, money, publishing, security and its own rules, checks it can't fix and unclear specs. Only used by conveyor. Autonomous sets hands-off; the other presets set careful | `[organiser] autonomy` | works (v2) |
| Push after merge | No (default), or yes: conveyor pushes the default branch after each merge. Autonomous sets yes; the other presets set no | `[organiser] push_after_merge` | works (v2) |
| Session housekeeping | Archive after merge: yes archives a merged task's session without asking; no asks first. Set it by hand if it is missing: the settings screen then shows no, while `/hive:organise` takes it as yes ([config](config.md)) | `[organiser] archive_after_merge` | works (v2) |

## Presets
Starter `hive.toml` files in `templates/presets/`; pick one, then adjust.

| Preset | For | In short |
|---|---|---|
| [Quick prototype](../templates/presets/prototype.toml) | Trying an idea fast | Developer and Tester only; you're involved for failures only; up to 4 in parallel |
| [Careful](../templates/presets/careful.toml) | Shared or long-lived code | Every role except Designer; you approve plans and every merge; 2 in parallel |
| [UI-heavy](../templates/presets/ui-heavy.toml) | Apps like kiln | Designer on, design review on UI tasks, manual checks on; 3 in parallel |
| [Autonomous](../templates/presets/autonomous.toml) | Running unattended | Every role; conveyor on, hands-off, push after merge, overlapping tasks rebased, clean reviews merged, plans not asked, finished sessions archived; 4 in parallel |

A preset fills the roles, involvement and parallel work; the project's name, checks and file lists stay as they are.

### Autonomous and its safeguards
- **Only you turn it on.** Pick it and press **Fill the form**: that fills in the form and says what will run without asking and what still asks; `hive.toml` changes when you press Save. hive's skills and tools never apply a preset. hived can't enforce that: saving needs the dashboard's token, which any program on this computer can read, and `hive.toml` is a file a session can write. Git is what shows you such a change.
- **Checks.** With no command under "Before an agent stops", the form warns, there and beside Save, that nothing would catch a bad change before it is merged. It warns for any settings that merge without asking, and never blocks Save.
- **Commit `hive.toml` after you save.** Merges wait while it has uncommitted changes, and new sessions start from the commit, so a check you just added isn't in theirs until then.
- **What [always asks](components/organiser.md#what-always-asks)** still does, and a manual check the organiser can't do itself still comes to you.
- **Turning it off:** pick another preset, press **Fill the form**, then Save; picking alone changes nothing. Each of the others sets conveyor off, autonomy careful and push after merge no, and the form says when that changes something.
- **A click may still be needed:** the desktop app may refuse to start a session on a turn an event began, and then the organiser leaves a session card for you to click ([organiser](components/organiser.md#when-it-stops)).

All of these can be edited on the dashboard's settings screen (v2), which also applies presets. With `approve_plans = "yes"`, a new plan waits in `spec` for your yes, under every autonomy setting. So does an idea hive worked out for you; one you added straight to `planned` stays there, and hive asks before it starts it.
