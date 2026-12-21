---
name: retro
description: Write a short retro of a hive run from its events (.hive/retro-<date>.md) - time in each stage, gate attempts, review findings, time waiting on you, friction with hive - and propose lessons for hive's lessons log. Optional start, e.g. /hive:retro 2026-12-01.
---
Argument: where to start, a date (`2026-12-01`) or a UTC time (`2026-12-01T09:00:00Z`). Without one, start where the newest `.hive/retro-*.md` ended (its `period` line), else at the first event. Run it in the project's main checkout: a worktree's `.hive/events.jsonl` holds only that worktree's events.

1. **Numbers.** Run, from the project root:
   ```
   bash ${CLAUDE_PLUGIN_ROOT}/skills/retro/events.sh > "${TMPDIR:-/tmp}/hive-events.jsonl"
   jq -s --arg now "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg since "<start or empty>" \
     -f ${CLAUDE_PLUGIN_ROOT}/skills/retro/stats.jq "${TMPDIR:-/tmp}/hive-events.jsonl"
   ```
   `events.sh` reads hived's `GET /api/projects/{p}/events` when hived answers, else `.hive/events.jsonl`, and says which on stderr. Use its numbers as they are; don't recount events by hand. If it fell back to the file while hived is running, say the retro misses every event hived took directly (most of them).
2. **Questions about hive:** with hived (`${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files`), the open ones with `about: hive` from `roundup`; without, every `.hive/questions.md` entry with `about: hive` raised in the period. Events don't record `about`, so answered questions only show from the file.
3. **Write `.hive/retro-<today>.md`** (add `-2`, `-3` if it exists), under about 80 lines:
   - `# Retro: <project>, <from date> to <to date>` and a `period:` line with the exact times, the source and the event count.
   - **Tasks:** one table row per task: stage now, time in each stage (`building`, `verifying`, `review`, `needs-you`), gate runs / fails / gave up, findings by severity, times sent back to `building` and why.
   - **Waiting on you:** total time in `needs-you`, by reason (`merge`, `manual-check`, `answer`, `gate-exhausted`, …), and the longest waits. Waits still open are marked "still waiting".
   - **Gates and reviews:** tasks whose gate failed most, gates that gave up, repeated findings (same file or same kind), and gate runs or findings not tied to a task.
   - **Friction with hive:** the questions from step 2, one line each with its id.
   - **Proposed lessons:** three to five, each in the template of `${CLAUDE_PLUGIN_ROOT}/docs/lessons.md` (what happened, why, what should change in hive, naming the file). Base each on numbers above or a question; skip anything a single event explains. If the run went cleanly, say so and propose fewer.
4. Reply with the file path, three lines on where the time went, and the proposed lessons' titles. The lessons are proposals for hive's `docs/lessons.md`: don't write them there. Offer to record any that need a decision as `/hive:ask` questions (`about: hive`).

**Prompts that need the person:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`: one decision per prompt; the options in the prompt, one line each (for `ask`, as `- ` lines in `context`); never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer.
