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
6. Present them and ask which to fix. After fixing, the stop gate re-runs automatically.
