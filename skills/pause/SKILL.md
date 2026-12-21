---
name: pause
description: Pause this project's hive checks. While paused, the Stop and SubagentStop gates skip on_stop and let sessions stop, /hive:build refuses to start and /hive:organise starts nothing. Undo with /hive:resume.
---
Run `${CLAUDE_PLUGIN_ROOT}/scripts/pause.sh pause skill` from the project folder. It writes the marker `hive-paused` in the project's git common dir (so every worktree of the project is paused) and sends a `project.paused` event; it works with or without hived.

Then say what it printed: that the project is paused (and since when), that the gates now let every stop through without running `checks.on_stop`, that `/hive:build` refuses and `/hive:organise` starts nothing, and that `/hive:resume` turns it back on. If it said "already paused", say that. The dashboard and panel show the same state and have a Resume button.

Pausing doesn't stop work already running: agents keep going, they just aren't checked when they stop.
