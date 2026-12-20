#!/usr/bin/env bash
# Appends an event to .hive/events.jsonl (format: docs/events.md).
#   As a hook (no arguments): SessionStart, SessionEnd, SubagentStart, SubagentStop, input on stdin.
#   From a skill: event.sh <kind> [data-json] [task], e.g.
#     event.sh task.stage '{"from":"building","to":"review"}' T3
source "$(dirname "$0")/lib.sh"

if [ $# -gt 0 ]; then
  hive_event "$1" "${2:-}" "" "" "${3:-}"
  exit 0
fi

input="$(cat)"
command -v jq >/dev/null || exit 0
get() { printf '%s' "$input" | jq -r --arg k "$1" '.[$k] // empty | strings' 2>/dev/null; }
session="$(get session_id)"; agent="$(get agent_type)"

case "$(get hook_event_name)" in
  SessionStart) hive_event session.start "$(jq -cn --arg s "$(get source)" '{source: $s}')" "" "$session" ;;
  SessionEnd)   hive_event session.end   "$(jq -cn --arg r "$(get reason)" '{reason: $r}')" "" "$session" ;;
  SubagentStart|SubagentStop)
    kind=agent.start; [ "$(get hook_event_name)" = SubagentStop ] && kind=agent.stop
    case "$agent" in hive:*|implementer|planner|reviewer|tester) ;; *) exit 0 ;; esac
    model="$(sed -n -E 's/^model:[[:space:]]*([a-z]+).*/\1/p' \
      "${CLAUDE_PLUGIN_ROOT:-$(dirname "$0")/..}/agents/${agent##*:}.md" 2>/dev/null | head -n 1)"
    hive_event "$kind" "$(jq -cn --arg r "${agent##*:}" --arg m "$model" --arg id "$(get agent_id)" \
      '{role: $r, model: $m, agent_id: $id}')" "$agent" "$session" ;;
esac
exit 0
