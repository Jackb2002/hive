---
name: ask
description: Record a question or uncertainty about the project so it shows up in the roundup (hived's questions). Use when the user is unsure about part of the plan, e.g. /hive:ask how do parallel sessions share the board?
---
First check hive's tools, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hive-needs-hived` says; without them, say `hive needs hived` in one line and stop.

1. Find the most relevant doc link. Decide `about`: `hive` if it's about hive itself (a hive command, agent, hook or file format misbehaving or unclear); otherwise `project`.
2. Record it: call `ask(question, task?, about, context)`, with the short options (`- ` lines) and then the doc link as `context`. Pass `task` only when the question blocks that task: hived moves the task to `needs-you` until it's answered. Report the `Q<n>` it returns.
3. If the docs already answer it, say so with the link, and ask whether to mark it answered.

**Writing the question:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`. One decision; put the short options in `context` as lines starting with `- ` (one per line, each saying what happens if chosen), then the doc link on its own line. The dashboard and panel turn each `- ` line into an answer button and keep the free-text box. Never write "see file X to decide".

**Answering** (here, or whenever the user answers a question): `answer(id, text)` with the decision and why. If the question had a task, it stays in `needs-you`: ask where it goes next and move it with `move_task` (usually `building`).
