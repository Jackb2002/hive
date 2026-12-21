---
name: resume
description: Resume this project's hive checks after /hive:pause. The Stop and SubagentStop gates run on_stop again and /hive:build and /hive:organise work as usual.
---
Run `${CLAUDE_PLUGIN_ROOT}/scripts/pause.sh resume skill` from the project folder. It removes the marker `hive-paused` from the project's git common dir and sends a `project.resumed` event; it works with or without hived.

Then say what it printed: the project is resumed and the gates check again, or that it wasn't paused.
