# hive

**A software factory for Claude Code.** Give hive a spec. It turns it into a task board, has agents build the tasks in parallel, and lets nothing through until your project's own checks pass and a separate agent has reviewed it. You decide how much of that runs without asking you.

![The hive dashboard: what needs you at the top, the task board by stage, the agents at work and the event log](docs/images/board.png)
<sub>The dashboard, with sample data.</sub>

- **Parallel without collisions.** Every task gets its own session, git worktree and branch. By default, tasks that would touch the same files don't run at once.
- **Checked, then reviewed.** An agent can't just say it's finished: your lint and tests run first, and failures go straight back to it. A reviewer that didn't write the code then reads the change.
- **One place to look.** A live dashboard shows who is building what and the few things that need you: a merge, a question, a check by hand.
- **As hands-off as you like.** Approve every step, or let hive rate each task's risk and run whatever your setting allows.
- **Any language.** The checks are whatever commands you put in `hive.toml`.

**Status:** version 0.1.0, in daily use building itself. It has only been run on Windows so far; it is written for macOS and Linux too, but not yet checked there.

## How it works

```mermaid
flowchart LR
    spec["Your spec"] -- "/hive:plan" --> board["Task board"]
    board --> build["Build, in its own worktree"]
    build --> gate{"Your checks"}
    gate -- "fail" --> build
    gate -- "pass" --> review{"Review"}
    review -- "problems" --> build
    review -- "clean" --> merge["Merge, then checks again on main"]
    merge --> done["Done"]
```

| Piece | What it is |
|---|---|
| **The `hive` plugin** | The `/hive:` commands, eight agents (one per role, from architect to writer) and the hooks that run your checks |
| **`hived`** | A small Rust server on your machine. It holds the board and the event log, and serves the dashboard on `http://127.0.0.1:7473` |
| **`hive-panel`** (optional) | The board beside the chat in the Claude desktop app, with buttons to approve, answer and pause |

## Install

You need `git`, `bash`, `curl`, `jq`, [Rust](https://rustup.rs) with a C compiler, and Claude Code. [docs/install.md](docs/install.md) has the commands for each system.

**1. Build `hived`,** once, from where you cloned hive (use Git Bash on Windows):

```bash
HIVE="$HOME/hive"   # wherever you cloned it
cargo install --path "$HIVE/hived"
```

**2. Add the plugin,** from the folder of the project you want hive in:

```bash
claude plugin marketplace add "$HIVE" --scope local
claude plugin install hive@hive-local --scope local
claude plugin install hive-panel@hive-local --scope local   # optional
```

`--scope local` turns hive on in that project only; `--scope user` turns it on everywhere. No `claude` on your PATH? `/plugin marketplace add <path>` and `/plugin install hive@hive-local` do the same inside a session.

## Your first project

1. **Copy the settings file** into your project's root, and add the event log to `.gitignore`:

   ```bash
   cp "$HIVE/templates/hive.toml" .
   echo ".hive/events.jsonl" >> .gitignore
   ```

2. **Fill in `hive.toml`:** the project's name, its spec, and the commands that must pass.

   ```toml
   [project]
   name = "my-project"
   spec = "PLAN.md"                          # what the planner reads
   serial_files = "Cargo.toml, Cargo.lock"   # only one task at a time may change these

   [checks]
   on_edit = "cargo fmt"                                          # after every edit: keep it fast
   on_stop = "cargo clippy -- -D warnings && cargo test"          # before an agent may finish
   ```

3. **Commit both files.** Each task starts from your last commit.
4. **Open a new Claude Code session** in the project and run `/hive:plan`. It turns the spec into tasks on the board.
5. **Run `/hive:organise`** in the same session. It shows what's ready and offers to start it, one session per task. To build a single task yourself, use `/hive:build T1`.
6. **Watch it** on `http://127.0.0.1:7473`, and deal with whatever appears under **Needs you**.

## How much runs without you

hive rates each task low, medium or high risk. You choose, per project, how much it may do unasked. Pick a preset on the dashboard's **Settings** screen, press **Fill the form**, then **Save**, and commit `hive.toml`.

| Preset | For | What you do |
|---|---|---|
| **Quick prototype** | Trying an idea fast | Step in when something fails |
| **Careful** | Shared or long-lived code | Approve plans and every merge |
| **UI-heavy** | Apps people look at | Check the things only eyes can judge |
| **Autonomous** | Running unattended | Answer what always asks. Tasks start, merge and push by themselves |

Under every setting, hive is told to ask first about possible data loss, spending money, anything that reaches outside the repo, security and its own rules, checks it can't fix, and specs too unclear to build. Some of those the server enforces and some rely on the organiser noticing them: [what always asks](docs/components/organiser.md#what-always-asks) says which. All the settings are in [docs/settings.md](docs/settings.md).

## See what happened

![The Timeline: one lane per task, coloured by stage, with check results, review findings and time spent waiting on you](docs/images/timeline.png)
<sub>The Timeline, with sample data.</sub>

The dashboard's **Timeline** draws a run with a lane per task and plays it back. It makes the slow parts plain, above all the time tasks spent waiting on you.

## Commands

| Command | What it does |
|---|---|
| `/hive:plan` | Turns the project's spec into tasks on the board |
| `/hive:organise` | Runs the project from one session: starts tasks, collects what needs you, merges in order. Forms: `start T3 T5`, `report`, `merge T3` |
| `/hive:build [T3]` | Builds one task with the agent for its role. With no id, takes the next ready one |
| `/hive:review` | Reviews the current branch, with a tester too unless the task is low risk, then fixes or offers fixes |
| `/hive:merge [T3]` | Merges finished tasks into the main branch one at a time and reruns the checks. Never pushes |
| `/hive:status` | What's ready, in progress, blocked, and needs you |
| `/hive:ask <question>` | Records a question, so it shows on the dashboard and in the roundup |
| `/hive:roundup` | Writes `ROUNDUP.md`: where the project stands and what's next |
| `/hive:handover [T3 or focus]` | Writes a brief for a new session |
| `/hive:retro [date]` | Looks back over a run and proposes lessons |
| `/hive:pause`, `/hive:resume` | Turns hive's checks and starts off and on for this project |

## If something's wrong

| You see | Do this |
|---|---|
| `hive needs hived` | The server isn't connected. Check that `hived` is on your PATH (`cargo install` puts it in `~/.cargo/bin`), then start a new session |
| Merges wait and nothing says why | See whether `hive.toml` has uncommitted changes, and whether the project is paused |
| An agent finished but the checks never ran | Check that `on_stop` isn't empty in the committed `hive.toml` |
| `Access is denied` when updating `hived` on Windows | A session is still using it. Follow [Updating hived](docs/install.md#updating-hived) |

## Learn more

- [Architecture](docs/architecture.md): the pieces and how a task flows through them
- [The organiser](docs/components/organiser.md): running many tasks from one session, and how risk is rated
- [Settings](docs/settings.md) and the [`hive.toml` format](docs/config.md)
- [Installing and updating](docs/install.md), and hive's own checks
- [Lessons](docs/lessons.md): what has gone wrong so far, and what changed
- [Plan](PLAN.md): the full list of docs, and what's next
