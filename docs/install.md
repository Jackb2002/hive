# Installing hive locally

[← plan](../PLAN.md)

hive runs on macOS, Linux and Windows. It is three things: a Claude Code plugin (skills, agents, hooks), the `hived` program it starts, and an optional [panel mod](components/panel-mod.md).

## What each system needs
hive needs `git`, `bash`, `curl`, `jq`, Rust (stable, 1.88 or newer, from [rustup](https://rustup.rs)) and a C compiler to build `hived`, and Claude Code (the `claude` program; the desktop app bundles it). Running hive's own tests also needs Python 3, as `python3` or `python`.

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

## hived (v1)
hive needs hived: the board lives only in its database, and every skill reads and changes it through the plugin's MCP server ([skills](components/skills.md#hive-needs-hived)). If a skill says `hive needs hived: the hive MCP server isn't connected`, install or rebuild hived as here and start a new session.

The plugin starts `$HIVED` if set, else `hived` on PATH (`cargo install` puts it in `~/.cargo/bin`), else `hived/target/release/hived` in the clone. Details: [hived](components/hived.md#starting-it).

## Updating hived
After pulling a new version, build it, put it in place and roll the dashboard over to it without waiting for sessions to end. `hived upgrade` runs the pending migrations on a copy of `~/.hive/hive.db` first and stops with the error if one fails, leaving the database as it was. Otherwise it migrates the database, asks the older hived serving port 7473 to hand over (that one keeps its MCP session) and serves the dashboard; the footer shows the serving build's version, commit and start time. A hived built before T19 can't hand over: the first time, `hived upgrade` waits (trying every 5 s) and serves once the old one's session ends.

Run `hived upgrade` in a terminal of your own, not from a session, so it outlives the session.

**macOS and Linux**
```bash
cargo install --path "$HIVE/hived"
nohup hived upgrade >> ~/.hive/upgrade.log 2>&1 &
```

**Windows** (Git Bash). A running `hived.exe` can't be overwritten, so `cargo install` fails with `Access is denied` while any session is open. It can be renamed, though: build into a folder nothing runs from, move the old one aside, and copy the new one into its place. Open sessions carry on with the old one until they end.
```bash
cargo build --release --manifest-path "$HIVE/hived/Cargo.toml" --target-dir "$HOME/.hive/target"
```
Only once that has succeeded:
```bash
bin="$HOME/.cargo/bin"
rm -f "$bin"/hived.old-*.exe 2>/dev/null          # left by earlier updates
mv "$bin/hived.exe" "$bin/hived.old-$(date +%s).exe"
cp "$HOME/.hive/target/release/hived.exe" "$bin/hived.exe"
nohup "$bin/hived.exe" upgrade >> ~/.hive/upgrade.log 2>&1 &
```
To go back, move the `hived.old-…exe` file back to `hived.exe`. (A database the new build has migrated stays migrated, and an older hived refuses it.)

## hive's own checks
From the clone, in Git Bash on Windows:
```bash
for f in scripts/*.sh; do bash -n $f || exit 1; done
(cd hived && cargo clippy --all-targets -- -D warnings && cargo test)
for f in scripts/test-*.sh; do bash $f || echo "FAILED $f"; done
claude plugin test mod/hive-panel
```
The script tests print `SKIP:` and the reason for what a system can't do (on Windows: read-only folders, symlinks, a full disk). The panel tests need a Claude Code that can stream (see [Panel](#panel)). `.github/workflows/checks.yml` runs all of this on the three systems, only when started by hand.
