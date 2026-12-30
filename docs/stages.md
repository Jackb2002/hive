# Contract: stages

[← plan](../PLAN.md)

The route every task takes. The board, hived and the dashboard all use these names. **Changing them is a breaking change.**

```
backlog → spec → planned → building → verifying → review → needs-you → done
                    ▲
                    └── any stage but `done` can go to `blocked`, and back when unblocked
```

| Stage | Meaning | Owner | Moves on when |
|---|---|---|---|
| `backlog` | An idea, not yet specified | You | Someone writes a spec |
| `spec` | Spec being written or reviewed | Lead | Spec linked and approved |
| `planned` | On the board with dependencies and file limits. **Ready** = planned with every dependency `done` | Lead (planner) | An agent claims it |
| `building` | An agent is working on it in its own worktree | Senior | The gate (lint + tests) lets the agent finish: it passed, or its retries are used up |
| `verifying` | The gate's result is in: a short step before the next stage. The gate itself runs while the task is in `building` | `/hive:build` | Passed → `review`, or `needs-you` if [manual items](board-format.md#manual-items) are unticked; retries used up → `needs-you` |
| `review` | Reviewer agent on the diff, plus the tester in the [full process](#two-processes) | Lead + Junior | No blocking findings (critical or high, or a failing tester test). Blocking findings → back to `building`. A [wrong spec](components/organiser.md#when-the-design-is-wrong) → `needs-you` (a `Design:` question), not to merge. Clean → `needs-you` (merge). `/hive:merge` then merges with or without your approval, depending on `[workflow] needs_you` |
| `needs-you` | Waiting for a person: manual checks, merge, decision, answer or permission | You | You act: manual checks ticked → `review`; merged → `done`; sent back, or a merge that conflicts or fails its checks → `building` |
| `done` | Merged | — | — |
| `blocked` | Can't continue; the reason is recorded. Also a task held while its [design is in question](components/organiser.md#when-the-design-is-wrong) | Whoever unblocks it | Reason cleared |

## Why `needs-you` is a stage
Everything that waits for a person shows up in one place, and the time tasks spend there is the main measure of how well the factory runs. See [what you're needed for](components/dashboard.md#needs-you).

## Two processes
A task's [rating](components/organiser.md#how-hive-rates-a-task) sets how much checking it gets.

| | Light | Full |
|---|---|---|
| When | `risk` is `low`, no `asks`, and the diff touches nothing on the [always-ask list](components/organiser.md#what-always-asks) (hive's own gate, pause, permission, conveyor and autonomy rules included) | Everything else: `medium`, `high`, no level, or in doubt |
| Stop gate | Runs `checks.on_stop` | The same |
| Tests run while building | Only those for what changed | The agent's choice |
| Review | `reviewer`, one pass, no `tester` | `reviewer` and `tester` |
| Fixes | `medium` and above, unasked; `low` only listed in the report | You're asked which; `critical`, `high` or a failing tester test sends the task back |
| After fixes | `reviewer` looks once, at the fixes only. `critical` or `high` still open: the task is high risk, full process, and it can't go to merge until the board says `high` | As for any review |

`/hive:review` reads the diff against the list itself before choosing. The stop gate is unchanged, and risk never skips it.

## Is it faster?
Minutes in `building`, `verifying` and `review`, from the board's `task.stage` events (2026-12-22), for the finished tasks from T20 to T32:

| T20 | T21 | T24 | T25 | T28 | T30 | T32 | T31 |
|---|---|---|---|---|---|---|---|
| 43 | 50 | 31 | 65 | 51 | 33 | 22 | 111 |

So 22 to 65, apart from T31 (76 of its 111 in review; rated `low`, but it took the full process). No task has run the light process yet. To compare, run this, which only reads the database: it prints those tasks, then the first three tasks rated `low` that were claimed after T42 merged (none until they exist). Time with a session closed counts too.

```bash
python - <<'EOF'
import json, sqlite3
from datetime import datetime
from pathlib import Path
db = sqlite3.connect((Path.home() / '.hive/hive.db').as_uri() + '?mode=ro', uri=True)
q = lambda sql, *a: db.execute(sql, a).fetchall()

def minutes(task):
    ev = [(datetime.fromisoformat(t.replace('Z', '+00:00')), json.loads(d)['to']) for t, d in q(
        "select ts, data from events where project='hive' and task=? and kind='task.stage' order by id", task)]
    return round(sum((b[0] - a[0]).total_seconds() for a, b in zip(ev, ev[1:])
                     if a[1] in ('building', 'verifying', 'review')) / 60)

done = {t for t, in q("select id from tasks where project='hive' and stage='done'")}
print('before', {t: minutes(t) for t in (f'T{n}' for n in range(20, 33)) if t in done})
low = [t for t, in q('''
    select e.task from events e join tasks t on t.project = e.project and t.id = e.task
    where e.project = 'hive' and e.kind = 'task.claim'
      and case when t.risk = 'high' and t.risk_level is not null then t.risk_level else t.risk end = 'low'
      and t.asks is null
    group by e.task
    having min(e.id) > (select min(id) from events where project = 'hive' and task = 'T42'
        and kind = 'task.stage' and json_extract(data, '$.to') = 'done')
    order by min(e.id) limit 3''')]
print('low risk', {t: minutes(t) if t in done else 'not done' for t in low})
EOF
```
