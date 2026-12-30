# Architecture

[← plan](../PLAN.md)

## Flow

```
SPEC / PLAN docs
      │  /hive:plan (planner agent)
      ▼
board in hived ── tasks with dependencies, done criteria and spec links (MCP tools)
      │  /hive:build T<n>   (one per session, each in its own worktree)
      ▼
agent for the task's role (implementer by default) ──edits──► post-edit hook (format)
      │ tries to stop
      ▼
stop gate (lint + test from hive.toml) ── fails → sends the errors back, retries (max_stop_retries)
      │ passes
      ▼
/hive:review ── reviewer + tester agents (low risk: reviewer only) ── findings → fix → gate again
      │ clean
      ▼
needs-you: you approve the merge (or, with needs_you set to failures or manual-checks, clean reviews merge without you)
      │
      ▼
/hive:merge ── rebase, merge, checks on main ── task done
```

`/hive:organise` runs this loop from one session, with a child session per task ([organiser](components/organiser.md)). hive's own tasks are built this way.

## Pieces

| Piece | Type | Doc |
|---|---|---|
| Planning, building, reviewing, status | Skills | [skills](components/skills.md) |
| Single-job workers | Subagents, one per role | [agents](components/agents.md) |
| Quality gates | Hooks + scripts | [hooks](components/hooks.md) |
| Stages | Contract | [stages](stages.md) |
| Task board | Held in hived's database (a file in v0; only hived since T24) | [board-format](board-format.md), [hived](components/hived.md) |
| Events | hived, with `.hive/events.jsonl` as fallback when hived is down | [events](events.md) |
| Live dashboard | Served by hived | [dashboard](components/dashboard.md) |
| Organiser | Skill `/hive:organise`, with child briefs from `/hive:handover` | [organiser](components/organiser.md) |
| Project summary | Skill → `ROUNDUP.md` (+ page), and the `roundup` tool in hived. No panel tab was built | [roundup](components/roundup.md) |
| Dashboard in the app | Desktop app mod: live from hived, with actions. Shows "hived not running" when hived is down | [panel-mod](components/panel-mod.md) |

## The known problem in v0
In v0 each worktree had **its own copy** of `.hive/board.md` and `.hive/events.jsonl`. A task claimed in one session wasn't visible in the others, and there was no single place to watch. A person assigned task ids by hand (`/hive:build T3`) and updated the board after merging. v1 fixed this with [hived](components/hived.md): one shared board and event store per machine, with the [live dashboard](components/dashboard.md) on top. Since T24 the board lives only in hived. There is no board file in the repo, and hive needs hived ([skills](components/skills.md#hive-needs-hived)).

## Beyond one machine (designed, not built)
hived shares a board between the sessions of one machine. The [shared hived](shared-hived.md) design extends that to several machines and accounts: one hosted hived holds the board, each machine's own hived relays to it and keeps that machine's test slots, and branches travel through the git remote. Local use stays the default.
