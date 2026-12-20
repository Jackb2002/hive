---
name: ask
description: Record a question or uncertainty about the project in .hive/questions.md so it shows up in the roundup. Use when the user is unsure about part of the plan, e.g. /hive:ask how do parallel sessions share the board?
---
1. Read `.hive/questions.md` (create it with a `# Open questions` heading if missing). Format: `${CLAUDE_PLUGIN_ROOT}/docs/components/roundup.md#questions-file-format-hivequestionsmd`.
2. Add the question as the next `Q<n>` with `status: open`, today's date, and a link to the most relevant doc. Set `about: hive` if it's about hive itself (a hive command, agent, hook or file format misbehaving or unclear); otherwise `about: project`. Then run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `question.open '{"id":"Q<n>","text":"<the question>"}'`.
3. If the docs already answer it, say so with the link, and ask whether to mark it answered.
