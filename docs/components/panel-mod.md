# Panel mod

[← plan](../../PLAN.md)

A panel inside the Claude desktop app, beside the chat, showing the hive board for the project the session is in. Source: [`mod/hive-panel/`](../../mod/hive-panel/), built with the `plugin-authoring` skill.

## v0 (built): read-only, from files
- **Pane** `hive`: a **Needs you** box (tasks in `needs-you` with their open manual checks, plus open questions from `.hive/questions.md`), then one column per stage in [route order](../stages.md), empty stages left out. Each task shows its id, title, and `ready`, its owner branch, or what it waits for. Columns sit side by side in a wide pane and stack in a narrow one.
- **Status line**: `kiln · 2 building · 1 needs you · 3 ready`.
- **Command** `/hive-board` opens the pane. It opens by itself at session start when the project has a board.
- Reads `.hive/board.md` and `.hive/questions.md` under the session's project root every 3 seconds; never writes. Parsing follows the [board format](../board-format.md) and lives in `mod/hive-panel/hooks/board.ts`, tested with `claude plugin test mod/hive-panel`.
- Install: see [install](../install.md#panel).

## What a mod can do (checked 2026-12-20)
Panes, a status line, toasts, bands above the prompt and slash commands; read files (`$.fs`), run commands and timers (`$.clock.every`); keep state across reloads (`$.state`). So the panel needs no server for a read-only view.

## Later
- **v1:** read from [hived](hived.md) instead of files, so every worktree's board shows as one; add the agents and events from the [dashboard](dashboard.md).
- **v2:** actions (approve, answer, merge) once they exist in the dashboard; a Roundup tab.
