# Installing hive locally

[← plan](../PLAN.md)

**Installed and checked on 2026-12-20** for the kiln project, scope `local` (written to `kiln/.claude/settings.local.json`, which git ignores).

## What was run (from the kiln folder)
```bash
claude plugin marketplace add /Users/jackpersonal/Projects/hive-kiln/hive --scope local
```
```bash
claude plugin install hive@hive-local --scope local
```
The desktop app bundles the `claude` program; if it isn't on your PATH, the same commands work in a session as `/plugin marketplace add …` and `/plugin install …`.

## How it loads
- The plugin is read straight from `hive/`, so edits to it apply when you start a new session. No reinstall needed.
- Scope `local` means hive is only on in sessions opened on the kiln folder. To use it elsewhere, run the same commands in that folder, or use `--scope user` for everywhere.

## Checks
```bash
claude plugin validate /Users/jackpersonal/Projects/hive-kiln/hive
```
```bash
claude plugin details hive@hive-local
```
`details` should list 10 skills, 8 agents and 6 hook events.

## Panel
The [panel mod](components/panel-mod.md) is a second plugin in the same marketplace. From the project folder (for example kiln):
```bash
claude plugin install hive-panel@hive-local --scope local
```
It loads in the next session opened on that folder (or after `/reload-plugins`); `/hive-board` opens the pane. Its actions need a hived with the v2 write routes, which reads its token from `~/.hive/token` (created by hived on first start). After `marketplace.json` or the mod changes, run `claude plugin marketplace update hive-local` first.

## Per project
Add `.hive/events.jsonl` to the project's `.gitignore`: it's a local log ([events](events.md)). A project that had a `.hive/board.md` before T24 gets it imported into hived once, then renamed `.hive/board.md.imported`; ignore both (`/.hive/board.md` and `/.hive/board.md.imported*`) and don't commit either.

## hived (v1)
hive needs hived: the board lives only in its database, and every skill reads and changes it through the plugin's MCP server ([skills](components/skills.md#hive-needs-hived)). If a skill says `hive needs hived: the hive MCP server isn't connected`, install or rebuild hived as below and start a new session. The plugin's MCP server needs the `hived` binary. Build and install it once, and again after hived changes:
```bash
cargo install --path /Users/jackpersonal/Projects/hive-kiln/hive/hived
```
Or set `HIVED` to a binary's path. Details: [hived](components/hived.md#starting-it).

After rebuilding, roll the dashboard over to the new build without waiting for every session to end:
```bash
nohup hived upgrade >> ~/.hive/upgrade.log 2>&1 &
```
It runs the pending migrations on a copy of `~/.hive/hive.db` first and stops with the error if one fails, leaving everything as it was. Otherwise it migrates the database, asks the older hived serving port 7473 to hand over (that one keeps its MCP session) and serves the dashboard; the footer shows the serving build's version, commit and start time. A hived built before T19 can't hand over: the first time, `hived upgrade` waits (trying every 5 s) and serves once the old one's session ends.

## On Windows
hived and the hooks run natively, no WSL needed. Before installing hived as above:
- Git for Windows (the hooks run in its bash), Rust with the Visual Studio C++ build tools, and `winget install jqlang.jq`.
- Add `C:\Program Files\Git\bin` to the end of your user PATH: the plugin starts hived through `sh`, which Git's installer doesn't put there. Then quit and reopen the Claude app.

Run hive's checks from Git Bash: in PowerShell `bash` is WSL's.
