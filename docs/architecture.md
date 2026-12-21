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
implementer agent ──edits──► post-edit hook (format)
      │ tries to stop
      ▼
stop gate (lint + test from hive.toml) ── fails → blocked, sees the errors, retries (max 3)
      │ passes
      ▼
/hive:review ── reviewer + tester agents ── findings → fix → gate again
      │
      ▼
person merges the branch, task marked done
```

## Pieces

| Piece | Type | Doc |
|---|---|---|
| Planning, building, reviewing, status | Skills | [skills](components/skills.md) |
| Single-job workers | Subagents | [agents](components/agents.md) |
| Quality gates | Hooks + scripts | [hooks](components/hooks.md) |
| Stages | Contract | [stages](stages.md) |
| Task board | File in v0, hived since v1; only hived since T24 | [board-format](board-format.md), [hived](components/hived.md) |
| Events | File in v0, hived in v1 | [events](events.md) |
| Live dashboard | Served by hived (v1) | [dashboard](components/dashboard.md) |
| Project summary | Skill → `ROUNDUP.md` (+ page), MCP tool in v1, panel tab in v2 | [roundup](components/roundup.md) |
| Dashboard in the app | Desktop app mod: from hived (v1), actions (v2); "hived not running" when it's down | [panel-mod](components/panel-mod.md) |

## The known problem in v0
Each worktree has **its own copy** of `.hive/board.md` and `.hive/events.jsonl`, so a task claimed in one session isn't visible in the others, and there's no single place to watch. In v0 a person assigns task ids by hand (`/hive:build T3`) and updates the board after merging. v1 fixes this with [hived](components/hived.md): one shared board and event store per machine, with the [live dashboard](components/dashboard.md) on top. Since T24 the board lives only in hived: there's no board file in the repo, and hive needs hived ([skills](components/skills.md#hive-needs-hived)).
