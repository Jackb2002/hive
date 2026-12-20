# Live dashboard (v1)

[← plan](../../PLAN.md)

A live control room for each project, served by [hived](hived.md). Open it in the desktop app's browser pane or a normal browser. Inside the app, the [panel mod](panel-mod.md) covers everything you act on; the dashboard keeps settings, the projects overview and the full event log.

```
 kiln ▾                                           3 agents active · 2 need you
┌ NEEDS YOU ───────────────────────────────────────────────────────────────┐
│ T4 diskmap: gate failed 3×, needs a decision    T2 app shell: ready to merge │
└──────────────────────────────────────────────────────────────────────────┘
 Ready      Building            Verifying           Review            Done
 T6 picker  T3 procmon          T5 clipboard        T2 app shell      T1 core
            Senior · sonnet     Senior · sonnet     Lead · opus
            wt/procmon · 12m    gate 2 of 3         2 findings
 Agents  Lead ●  Senior ●●  Junior ○                         Event log ▸
```

## Views
| View | Shows |
|---|---|
| **Projects** | Every hive project: agents active, tasks per stage, items needing you |
| **Board** | One column per [stage](../stages.md); cards show task, agent, level, branch, time in stage |
| **Needs you** | Pinned at the top; see below |
| **Agents** | Each agent with level, model, current task, and how long it's been working |
| **Task detail** | The task's spec link, done-when checklist, its full event timeline, gate results, review findings |
| **Event log** | Live list of events, filterable by task, agent or kind |
| **Flow** | Time spent per stage, gate pass rate, retries per task, time waiting for you |

## Needs you
Everything waiting for a person, oldest first. You're needed for:
| Reason | Example |
|---|---|
| Approve a plan | A new board from `/hive:plan` |
| Do manual checks | Click through a menu or hotkey the tests can't reach, then tick it |
| Answer a question | An agent or `/hive:ask` raised one |
| Grant a permission | Claude is waiting on an approval prompt |
| Decide after the gate gives up | Tests still failing after the retry limit |
| Approve a contract change | A task wants to change `kiln-core` |
| Merge | A reviewed branch is ready |

Everything else should flow without you. Time spent in this lane is the main measure of how well hive runs.

## Built with
Plain HTML and a small script served by hived; live updates from `/api/projects/{p}/stream`. No build step, so agents can change it easily.

## Actions (v2)
On needs-you items, cards and the task panel: tick a manual check, answer a question, approve a merge (with a note), send a task back to building, release a claim. Each sends the token from the page ([v2 contract](../v2-plan.md#safety-for-write-routes)); errors show hived's own text. A settings screen (`#/p/<project>/settings`) edits `hive.toml` with presets. `?demo` fakes the write routes in the page for trying the UI without a real project.
