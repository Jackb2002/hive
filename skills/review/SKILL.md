---
name: review
description: Review the current branch with the hive reviewer and tester agents, then offer fixes.
---
1. Find the task owned by the current branch: with hived (`${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hived-or-the-files`), the one in `list_tasks` whose `claim.branch` is this branch; without it, the one on `.hive/board.md` whose `owner` is this branch.
2. Pause the stop gate while the agents work, since the tester writes files the gate would check half-finished:
   `touch "$(git rev-parse --absolute-git-dir)/hive-agents-running"`
3. Run the `reviewer` and `tester` agents in parallel on the branch's diff. Give both the task's id, `spec` link, `files` and `done-when` from step 1 (they can't call hived's tools). When one finishes first, say only that you are waiting for the other; don't edit files either agent may be writing.
4. Once **both** have reported (or failed), resume the gate:
   `rm -f "$(git rev-parse --absolute-git-dir)/hive-agents-running"`
   Do this on every path out of the review, including errors or the user stopping it.
5. Merge their findings, remove duplicates, and sort by severity. For each, run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `review.finding '{"severity":"<s>","file":"<path>","summary":"<one line>"}'`.
6. **Move the task** (with hived, and only if it's in `review`; without hived, leave the board as it is). Findings are blocking when they're `critical` or `high`, or a tester test fails.
   - Blocking findings: `move_task(id, "building", "review")`, and list the blocking findings for the next build.
   - None: `move_task(id, "needs-you", "merge")`, always. A clean task still has to be merged: `/hive:merge` merges it without waiting for your approval when `[workflow] needs_you` is `failures` or `manual-checks`, and moves it to `done` itself.
7. Present the findings and ask which to fix. After fixing, the stop gate re-runs automatically; a task sent back to `building` goes through `/hive:build`'s moves again.

**Prompts that need the person:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`: one decision per prompt; the options in the prompt, one line each (for `ask`, as `- ` lines in `context`); never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer.
