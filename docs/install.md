# Installing hive locally

[← plan](../PLAN.md)

hive is written for macOS, Linux and Windows. The current version has only been run on Windows (2026-12-22); macOS and Linux are still to be checked (T29). It is three things: a Claude Code plugin (skills, agents, hooks), the `hived` program it starts, and an optional [panel mod](components/panel-mod.md).

## What each system needs
hive needs `git`, `bash`, `curl`, `jq`, a current stable Rust (from [rustup](https://rustup.rs)) and a C compiler to build `hived`, and Claude Code (the `claude` program; the desktop app bundles it). Running hive's own tests also needs Python 3, as `python3` or `python`.

**macOS**
```bash
xcode-select --install      # git and the C compiler
brew install jq             # curl and bash come with macOS
```

**Linux** (Debian and Ubuntu names)
```bash
sudo apt install git curl jq build-essential xdg-utils
```
`xdg-utils` is what `/hive-dashboard` opens the browser with.

**Windows** (PowerShell; no WSL needed)
```powershell
winget install Git.Git
winget install jqlang.jq
winget install Rustlang.Rustup   # with the Visual Studio C++ build tools when it asks
```
`git` must be on PATH, which Git's installer does by default. Nothing else of Git's has to be: the plugin starts `hived` through `git`, and the hooks run in Git's bash. After installing, quit and reopen the Claude app. For the tests, install Python from python.org or winget; the `python3` that only opens the Microsoft Store doesn't count. Run hive's scripts from Git Bash: in PowerShell, `bash` is WSL's.

## Install
Clone hive, then build `hived` once. In the commands below `HIVE` is the folder you cloned into (Git Bash on Windows).
```bash
HIVE="$HOME/hive"   # wherever you cloned it
cargo install --path "$HIVE/hived"
```
Then, from the project you want hive in:
```bash
claude plugin marketplace add "$HIVE" --scope local
claude plugin install hive@hive-local --scope local
```
If `claude` isn't on your PATH, `/plugin marketplace add …` and `/plugin install …` do the same in a session.

## How it loads
- The plugin is read straight from the clone, so edits to it apply when you start a new session. No reinstall needed.
- Scope `local` means hive is only on in sessions opened on that project (written to its `.claude/settings.local.json`). To use it elsewhere, run the same commands there, or use `--scope user` for everywhere.

## Checks
```bash
claude plugin validate "$HIVE"
claude plugin details hive@hive-local
```
`details` should list 12 skills, 8 agents and 6 hook events.

## Panel
The [panel mod](components/panel-mod.md) is a second plugin in the same marketplace. From the project folder:
```bash
claude plugin install hive-panel@hive-local --scope local
```
It loads in the next session opened on that folder (or after `/reload-plugins`); `/hive-board` opens the pane. Its actions need a hived with the v2 write routes, which reads its token from `~/.hive/token` (created by hived on first start). It follows changes live on a Claude Code that can stream (`$.http.stream`; 2.1.354 can, 2.1.330 can't and polls instead). After `marketplace.json` or the mod changes, run `claude plugin marketplace update hive-local` first.

## Per project
Add `.hive/events.jsonl` to the project's `.gitignore`: it's a local log ([events](events.md)). A project that had a `.hive/board.md` before T24 gets it imported into hived once, then renamed `.hive/board.md.imported`; ignore both (`/.hive/board.md` and `/.hive/board.md.imported*`) and don't commit either.

## Scratch project for a trial
To try hive without touching your live board, make a new git repo with a `hive.toml` ([format](config.md)) and `.hive/` entries in `.gitignore` as above. In it, install the plugins with scope `project`, which writes them to `.claude/settings.json`:
```bash
claude plugin marketplace add "$HIVE" --scope project
claude plugin install hive@hive-local --scope project
claude plugin install hive-panel@hive-local --scope project   # if the trial uses the panel
```
Add `env` to that file, so it reads like this (the marketplace path is your clone):
```json
{
  "enabledPlugins": { "hive@hive-local": true, "hive-panel@hive-local": true },
  "extraKnownMarketplaces": {
    "hive-local": { "source": { "source": "directory", "path": "C:/Users/you/hive" } }
  },
  "env": { "HIVE_PORT": "7480", "HIVE_DB": "C:/Users/you/hive-trial-data/hive.db" }
}
```
- `HIVE_PORT` is a spare port, never 7473, where your live hived listens.
- `HIVE_DB` is an absolute path outside `~/.hive` and outside the repo: hived writes its `token` next to it.

Commit all of it, `.claude/settings.json` included, on the default branch: child worktrees only get what is committed. Then open the trial's organiser yourself, as a session in that folder (a session can't open one in another project), and accept the trust prompt. Before starting any task, check that `http://127.0.0.1:7480` shows the trial's board. If it doesn't, stop: the session may be writing to your live hive.

## hived
hive needs hived: the board lives only in its database, and every skill reads and changes it through the plugin's MCP server ([skills](components/skills.md#hive-needs-hived)). If a skill says `hive needs hived: the hive MCP server isn't connected`, install or rebuild hived as here and start a new session.

The plugin starts `$HIVED` if set, else `hived` on PATH (`cargo install` puts it in `~/.cargo/bin`), else `hived/target/release/hived` in the clone. Details: [hived](components/hived.md#starting-it).

## Updating hived
Try the new build on your database first, and put it on PATH only once that has worked: any session you open starts the `hived` on PATH, which migrates the live database without a trial run. Sessions can stay open; they carry on with the old build until they end. Use a terminal of your own, not a session, so `hived upgrade` outlives the session.

**1. Build** into a folder nothing runs from, and copy the result to a name of its own (Git Bash on Windows):
```bash
cargo build --release --manifest-path "$HIVE/hived/Cargo.toml" --target-dir "$HOME/.hive/target"
```
Only once that has succeeded:
```bash
case "$(uname -s)" in MINGW* | MSYS*) exe=.exe ;; *) exe= ;; esac
new="$HOME/.hive/builds/hived-$(date +%s)$exe"
mkdir -p "$HOME/.hive/builds" && cp "$HOME/.hive/target/release/hived$exe" "$new"
```
**2. Upgrade** with that copy, and read what it says:
```bash
nohup "$new" upgrade > ~/.hive/upgrade.log 2>&1 &
sleep 5; cat ~/.hive/upgrade.log
```
You should see `ran cleanly on a copy` or `no migrations pending`. If you see `refusing to upgrade` or another error, stop here: PATH still has the old build, and a refusal has changed nothing.

`hived upgrade` runs the pending migrations on a copy of `~/.hive/hive.db`, then on the database itself, asks the older hived serving port 7473 to hand over (that one keeps its MCP session) and serves the dashboard; the footer shows the serving build's version, commit and start time. A hived built before T19 can't hand over: the first time, `hived upgrade` waits (trying every 5 s) and serves once the old one's session ends.

**3. Put it on PATH.** The old one is moved aside, not overwritten: Windows refuses to overwrite a running `hived.exe` (which is why `cargo install` fails there with `Access is denied` while a session is open), but lets it be renamed.
```bash
bin="$HOME/.cargo/bin"
mv "$bin/hived$exe" "$bin/hived.old-$(date +%s)$exe" && cp "$new" "$bin/hived$exe"
```
New sessions now start the new build. Files in `~/.hive/builds` and `hived.old-*` that nothing runs any more can be deleted; Windows refuses to delete one that is still running.

**Going back:** move the current `hived` aside in the same way, then copy the `hived.old-…` file to `hived`. Only do this when the update had no migrations: the database stays migrated, and while an older `hived upgrade` refuses it, an older `hived` in a session doesn't, and would write to a database newer than it knows.

## hive's own checks
From the clone, in Git Bash on Windows:
```bash
bash scripts/run-checks.sh      # the gate's own checks: script syntax, clippy, every hived test
for f in scripts/test-*.sh; do bash $f || echo "FAILED $f"; done
claude plugin test mod/hive-panel
```
`scripts/run-checks.sh` needs `jq`, as the hooks do. It runs the same tests as `cargo test`, several test files at once instead of one after another (a quarter of the cores, 2 to 4; a number after it sets another), and passes only if every file cargo built ran and passed.

How long it takes, on Windows with 16 cores (T50, 2026-12-23):

| | Before | After |
|---|---|---|
| The gate's checks, already compiled, nothing else running (three runs) | over 5 min | 42 to 52 s |
| Two gates at once (ten runs, all passing) | not measured | about 80 s |
| After a change to `hived/src`, with another project's checks running (17 s of it compiling and clippy) | over 5 min | 72 s |

With nothing to compile, the syntax check, clippy and the build take about 1 s together. The slowest test files, run side by side: `upgrade_handover` 31 s, `upgrade_edges` 16 s, `overlap_edges_renumber` 12 s, `http_stream_ping_edges` 10 s.

Each run gives its tests a temporary folder of its own and removes it afterwards. Before, a test could find what an earlier run with the same process id had left behind, and fail.

- **What was slow:** hived started `git` two or three times for nearly every request, at 27 ms each on Windows; one test did it 744 times. Ordinary folders are now read directly (`look_for_repo` in `hived/src/mcp/project.rs`), which makes hived's own answers faster too. The rest was test files waiting for their turn.
- **The floor is about 31 s, plus compiling.** `upgrade_handover` checks that an older hived leaves the port alone for longer than its three real 5 s tries (16 s), then takes it back once it's free (15 s). `upgrade_edges` (15 s) and `http_stream_ping*` (10 s) also wait for hived's real timeouts, and the `*renumber*` tests start hundreds of `git` and `bash` processes. Going lower means shortening those waits in test builds, which would stop testing the times hived really uses.

The script tests print `SKIP:` and the reason for what a system can't do (on Windows: read-only folders, symlinks, a full disk). The panel tests need a Claude Code that can stream (see [Panel](#panel)). `.github/workflows/checks.yml` runs all of this on the three systems, only when started by hand.
