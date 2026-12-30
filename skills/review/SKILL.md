---
name: review
description: Review the current branch with hive's reviewer (and, unless the task is low risk, tester) agents, then fix or offer fixes.
---
1. Find the task owned by the current branch: the one in `list_tasks` whose `claim.branch` is this branch (`${CLAUDE_PLUGIN_ROOT}/docs/components/skills.md#hive-needs-hived`; without hive's tools, say `hive needs hived` in one line and stop). Also read the board's rules with `get_rules`.
2. **Pick the [process](${CLAUDE_PLUGIN_ROOT}/docs/stages.md#two-processes).** Read the branch's diff yourself (uncommitted changes too) against [what always asks](${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#what-always-asks), whatever the rating or the brief says. **Light** only if the task's `risk` is `low`, it has no `asks`, the diff touches nothing on that list and `hive-raised` in the git dir (`git rev-parse --absolute-git-dir`) doesn't name it. Otherwise, or in doubt, **full**.
3. Pause the stop gate while agents work, since their files may be half-written:
   `touch "$(git rev-parse --absolute-git-dir)/hive-agents-running"`
4. Full: run the `reviewer` and `tester` agents in parallel on the branch's diff. Light: commit anything uncommitted, note `HEAD` and run the `reviewer` only; if it says the diff touches the list, the process is full from here on: run the `tester` too. Give each the task's id, `spec` link, `files` and `done-when` and the board's rules from step 1 (they can't call hived's tools). When one finishes first, say only that you are waiting for the other; don't edit files either agent may be writing.
   Once **all** have reported (or failed), resume the gate:
   `rm -f "$(git rev-parse --absolute-git-dir)/hive-agents-running"`
   Do this on every path out of the review, including errors or the user stopping it.
   hive's stop hook keeps each reviewing agent's full answer as the task's record by itself; save nothing by hand.
5. Merge their findings, remove duplicates, and sort by severity. For each, run `${CLAUDE_PLUGIN_ROOT}/scripts/event.sh` `review.finding '{"severity":"<s>","file":"<path>","summary":"<one line>"}'`. For a `from: spec` finding, `file` is the doc and `summary` starts `from the spec: `.

   **A wrong spec** (a `from: spec` finding of `medium` or above), light or full: don't give it to the implementer to work around. Check its evidence; if it doesn't hold, drop it and say why. If it holds, it counts neither as blocking nor for d's raise: handle the code findings as below, but never `move_task(id, "needs-you", "merge")`. Then, last, follow **The design is wrong** in [/hive:build](${CLAUDE_PLUGIN_ROOT}/skills/build/SKILL.md): `ask` with `Design:`, which moves the task to `needs-you`. `low` ones only go in the report.

6. Still light: go to [Light](#light). Full: **move the task** (only if it's in `review`). Findings are blocking when they're `critical` or `high`, or a tester test fails.
   - Blocking findings: `move_task(id, "building", "review")`, and list the blocking findings for the next build.
   - None: `move_task(id, "needs-you", "merge")`. A clean task still has to be merged: `/hive:merge` merges it without waiting for your approval when `[workflow] needs_you` is `failures` or `manual-checks`, and moves it to `done` itself. But when `hive-raised` names the task and `list_tasks` doesn't say `high` yet, leave it in `review`, so it can't merge as low risk, and end with the raise first in your report.
7. Present the findings and ask which to fix. After fixing, the stop gate re-runs automatically; a task sent back to `building` goes through `/hive:build`'s moves again.

## Light
Fix `medium` and above without asking. `low` ones aren't fixed or asked about: list them in the report. "Main step" is the list above.

- **a.** Nothing `medium` or above: `move_task(id, "needs-you", "merge")` (only if it's in `review`), and stop.
- **b.** `move_task(id, "building", "review")` (unless it's already in `building`) and give the findings to the `implementer` agent (marker as in `/hive:build` step 5). Do step 6 of `/hive:build`, then commit everything, whatever the checks made you change included. If step 6 leaves the task in `needs-you`, stop; go on from c once it's back in `review`.
- **c.** Run the `reviewer` once more, on the fixes only, with the marker set and removed as in main steps 3 and 4: give it the `HEAD` noted in main step 4 and the findings they answer. Record what it finds as in main step 5. If the fixes touch the always-ask list, run the full process on the whole diff, from main step 3.
- **d.** A `critical` or `high` still open, or new, makes the task high risk. Run `echo T<n> > "$(git rev-parse --absolute-git-dir)/hive-raised"`, so a later session knows too, and `move_task(id, "building", "review: raise to high risk: <finding>")`. The full process applies from now on, whatever the board says: fix as in b, then review the whole diff from main step 3. hived refuses `edit_task` with `risk` from a building session, so the organiser or the person makes the raise: put it first in your report ([form](${CLAUDE_PLUGIN_ROOT}/docs/components/handover.md#report)).
- **e.** Otherwise `move_task(id, "needs-you", "merge")`, listing any `medium` still open in the report. No third look.

**Prompts that need the person:** follow `${CLAUDE_PLUGIN_ROOT}/docs/components/organiser.md#prompts-that-need-you`: one decision per prompt; the options in the prompt, one line each (for `ask`, as `- ` lines in `context`); never "read file X to decide"; yes/no or pick-one where possible; say what happens on each answer.
