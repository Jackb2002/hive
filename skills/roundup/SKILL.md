---
name: roundup
description: Generate ROUNDUP.md, a short summary of where the project stands, how it fits together, open questions and the next step, from the project's own docs, board and git history. Use after a break or when unsure about parts of the plan.
---
Format and sources: `${CLAUDE_PLUGIN_ROOT}/docs/components/roundup.md`. Follow its section list exactly.

1. Read `hive.toml` for `project.spec`; if there's no `hive.toml`, use `PLAN.md` or `README.md`. Read the master doc and the docs it links (skim; don't read code unless a doc is unclear).
2. Read `.hive/board.md` and `.hive/questions.md` if present, the lessons log if the docs link one, `git log --oneline -20` and `git status --short`.
3. Write `ROUNDUP.md` in the project root:
   - Every claim comes from a file; link the doc it came from. Say "not tested yet" for anything the docs mark as untested.
   - Add gaps or contradictions you found between docs to **Open questions**, marked "found by roundup".
   - Keep it under about 150 lines. It's a summary, not a copy.
4. If the master doc doesn't link `ROUNDUP.md`, add one line linking it.
5. If a tool for publishing pages is available, offer to publish the roundup as a visual page. If `.hive/roundup-url` exists, update that page instead of making a new one, and save the link there.
6. Reply with the one-paragraph summary and the next step only.
