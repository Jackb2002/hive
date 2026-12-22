# Vision

[← plan](../PLAN.md)

## Goal
Make multi-agent development in Claude Code repeatable: any project with a spec and a `hive.toml` can be planned, built in parallel and checked the same way each time.

## Principles
1. **Checks beat opinions.** An agent is done when the gates pass, not when it says so.
2. **Contracts first.** Shared interfaces are fixed before work is split across agents.
3. **Isolation.** One task per session, one session per worktree, and each agent starts with a fresh context.
4. **State you can read.** Config and lessons live in the repo, where people and agents can read and diff them. The board lives in hived, where every session sees the same one; `hived export <project>` prints it as Markdown.
5. **Works with any language.** hive knows nothing about Rust; `hive.toml` names the commands.
6. **Small agents.** Each subagent has one job and only the tools it needs.
7. **Roles and levels.** Every piece of work goes to the right role (designer, developer, tester…) at the right level (Lead, Senior, Junior). Nobody designs, builds and tests their own work. ([roles](roles.md))

## Non-goals
- Replacing human review of merges.
- Running fully unattended. A person makes the decisions. By default a person approves every merge; a project can let clean reviews merge without it (`[workflow] needs_you`).
- Calling the Claude API directly. hive runs inside Claude Code and uses whatever plan it's logged into.
