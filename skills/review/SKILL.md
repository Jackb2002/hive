---
name: review
description: Review the current branch with hive's reviewer (and, unless the task is low risk, tester) agents, then fix or offer fixes.
---
1. Find the task owned by the current branch: the one in `list_tasks` whose `claim.branch` is this branch (`${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hive-needs-hived`; without hive's tools, say `hive needs hived` in one line and stop). Also read the board's rules with `get_rules`.
2. **Pick the [process](${CLAUDE_PLUGIN_ROOT}/docs/stages.md#two-processes).** Read the branch's diff yourself (uncommitted changes too) against [what always asks](${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#what-always-asks), whatever the rating or the brief says. **Light** only if the task's `risk` is `low`, it has no `asks`, the diff touches nothing on that list and no raise to high was asked for earlier. Otherwise, or in doubt, **full**.
3. Pause the stop gate while agents work, since their files may be half-written:
   `touch "$(git rev-parse --absolute-git-dir)/hive-agents-running"`
4. Full: run the `reviewer` and `tester` agents in parallel on the branch's diff. Light: commit anything uncommitted, note `HEAD` and run the `reviewer` only; if it says the diff touches the list, the process is full and the `tester` runs too. Give each the task's id, `spec` link, `files` and `done-when` and the board's rules from step 1 (they can't call hived's tools). When one finishes first, say only that you are waiting for the other; don't edit files either agent may be writing.
   Once **all** have reported (or failed), resume the gate:
   `rm -f "$(git rev-parse --absolute-git-dir)/hive-agents-running"`
   Do this on every path out of the review, including errors or the user stopping it.
5. Merge their findings, remove duplicates, and sort by severity. For each, run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `review.finding '{"severity":"<s>","file":"<path>","summary":"<one line>"}'`.
6. Light: go to [Light](#light). Full: **move the task** (only if it's in `review`). Findings are blocking when they're `critical` or `high`, or a tester test fails.
   - Blocking findings: `move_task(id, "building", "review")`, and list the blocking findings for the next build.
   - None: `move_task(id, "needs-you", "merge")`, always. A clean task still has to be merged: `/hive:merge` merges it without waiting for your approval when `[workflow] needs_you` is `failures` or `manual-checks`, and moves it to `done` itself.
7. Present the findings and ask which to fix. After fixing, the stop gate re-runs automatically; a task sent back to `building` goes through `/hive:build`'s moves again.

## Light
Fix `medium` and above without asking. `low` ones aren't fixed or asked about: list them in the report.
1. Nothing to fix: `move_task(id, "needs-you", "merge")` (only if it's in `review`), and stop.
2. `move_task(id, "building", "review")`, give the findings to the `implementer` agent (marker as in `/hive:build` step 5), commit, and do step 6 of `/hive:build`, which brings the task back to `review`.
3. Run the `reviewer` once more, inside the marker, on the fixes only: give it the `HEAD` noted in step 4 and the findings they answer. Record what it finds as in step 5. If the fixes touch the always-ask list, run the full process on the whole diff (from step 3).
4. A `critical` or `high` still open, or new, makes the task high risk: `move_task(id, "building", "review: raise to high risk: <finding>")` and put `raise T<n> to high risk: <finding>` in your report. hived refuses a building session's `edit_task` with `risk`, so the organiser or the person raises it (`edit_task(id, risk: "high", risk_reason)`). Don't wait: the full process applies now and for the rest of the task, whatever the board says. Fix, do step 6 of `/hive:build`, then review the whole diff from step 3.
5. Otherwise `move_task(id, "needs-you", "merge")`, listing any `medium` still open in the report. No third look.

**Prompts that need the person:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`: one decision per prompt; the options in the prompt, one line each (for `ask`, as `- ` lines in `context`); never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer.
