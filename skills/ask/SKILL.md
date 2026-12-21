---
name: ask
description: Record a question or uncertainty about the project so it shows up in the roundup (hived's questions when it's running, else .hive/questions.md). Use when the user is unsure about part of the plan, e.g. /hive:ask how do parallel sessions share the board?
---
First check whether hived is available, as `${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files` says.

1. Find the most relevant doc link. Decide `about`: `hive` if it's about hive itself (a hive command, agent, hook or file format misbehaving or unclear); otherwise `project`.
2. Record it:
   - **With hived:** call `ask(question, task?, about, context)`, with the short options (`- ` lines) and then the doc link as `context`. Pass `task` only when the question blocks that task: hived moves the task to `needs-you` until it's answered. Report the `Q<n>` it returns.
   - **Without hived:** read `.hive/questions.md` (create it with a `# Open questions` heading if missing). Format: `${CLAUDE_PLUGIN_ROOT}/docs/components/roundup.md#questions-file-format-hivequestionsmd`. Add the question as the next `Q<n>` with `status: open`, `about`, today's date and the link. Then run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `question.open '{"id":"Q<n>","text":"<the question>"}'`.
3. If the docs already answer it, say so with the link, and ask whether to mark it answered.

**Writing the question:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`. One decision; put the short options in `context` as lines starting with `- ` (one per line, each saying what happens if chosen), then the doc link on its own line. The dashboard and panel turn each `- ` line into an answer button and keep the free-text box. Never write "see file X to decide".

**Answering** (here, or whenever the user answers a question): with hived, `answer(id, text)` with the decision and why. If the question had a task, it stays in `needs-you`: ask where it goes next and move it with `move_task` (usually `building`). Without hived, set `status: answered` and `answer:` in `.hive/questions.md` and run `event.sh` `question.answered '{"id":"Q<n>","text":"<the answer>"}'`.
