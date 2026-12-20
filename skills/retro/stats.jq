# For /hive:retro: the numbers, per task, from hive events (docs/events.md).
#   events.sh | jq -s --arg now "$(date -u +%Y-%m-%dT%H:%M:%SZ)" [--arg since 2026-12-01] -f stats.jq
# Input: every event (jq -s). Stage times run from one task.stage event to the next; a task's
# current stage runs to `now` unless it is done. `since` keeps events at or after that time.

def secs: sub("\\.[0-9]+Z$"; "Z") | fromdateiso8601;
def dur: (. // 0 | floor) as $s
  | if $s < 60 then "\($s)s"
    elif $s < 3600 then "\($s / 60 | floor)m"
    elif $s < 86400 then "\($s / 3600 | floor)h \(($s % 3600) / 60 | floor)m"
    else "\($s / 86400 | floor)d \(($s % 86400) / 3600 | floor)h" end;

($now | secs) as $end
| ($ARGS.named.since // "") as $since
| map(select(type == "object" and (.ts | type) == "string" and .ts >= $since))
| sort_by(.ts) as $ev
| ($ev | map(select(.kind == "task.stage" and .task != null))) as $moves
| ($ev | map(select(.kind == "needs-you" and .task != null))) as $needs
| {
  period: {from: ($ev[0].ts // null), to: ($ev[-1].ts // null), events: ($ev | length)},
  tasks: (
    [$ev[] | .task | strings] | unique | map(. as $t | {
      task: $t,
      # Stage periods, each with its length; a needs-you period carries the reason sent with it.
      periods: ([$moves[] | select(.task == $t)] as $m
        | [range(0; $m | length) as $i
            | ($m[$i].ts | secs) as $start
            | (if $i + 1 < ($m | length) then ($m[$i + 1].ts | secs)
               elif $m[$i].data.to == "done" then $start else $end end) as $stop
            | {stage: $m[$i].data.to, from: $m[$i].ts, seconds: ($stop - $start),
               open: ($i + 1 == ($m | length) and $m[$i].data.to != "done"),
               reason: ($m[$i].data.reason // null)}
            | if .stage == "needs-you" then
                .from as $f | .why = ([$needs[] | select(.task == $t and .ts >= $f)][0].data.reason // .reason)
              else . end]),
      sent_back: [$moves[] | select(.task == $t and .data.to == "building"
                    and (.data.from | IN("review", "needs-you", "verifying")))
                  | {from: .data.from, reason: (.data.reason // null), ts}],
      gate: ([$ev[] | select(.kind == "gate.run" and .task == $t)]
             | {runs: length, fails: map(select(.data.result == "fail")) | length,
                exhausted: map(select(.data.result == "fail" and .data.attempt > .data.max)) | length}),
      findings: [$ev[] | select(.kind == "review.finding" and .task == $t) | .data],
      approvals: [$ev[] | select(.kind == "merge.approved" and .task == $t)] | length,
      ticks: [$ev[] | select(.kind == "task.tick" and .task == $t)] | length
    })
    | map(. + {
        stages: (.periods | map(select(.stage != "done")) | group_by(.stage)
                 | map({key: .[0].stage, value: (map(.seconds) | add | dur)}) | from_entries),
        needs_you: {total: ([.periods[] | select(.stage == "needs-you") | .seconds] | add | dur),
                    waits: [.periods[] | select(.stage == "needs-you")
                            | {why, waited: (.seconds | dur), open}]},
        stage_now: (.periods[-1].stage // null)
      } | del(.periods))
  ),
  untasked: {
    gate: ([$ev[] | select(.kind == "gate.run" and .task == null)]
           | {runs: length, fails: map(select(.data.result == "fail")) | length}),
    findings: [$ev[] | select(.kind == "review.finding" and .task == null) | .data]
  },
  questions: ([$ev[] | select(.kind == "question.answered") | .data.id] as $answered
    | [$ev[] | select(.kind == "question.open") | .data + {ts, task}
       | . + {answered: (.id | IN($answered[]))}])
}
