#!/usr/bin/env bash
# SessionStart, SessionEnd, SubagentStart: record the event in .hive/events.jsonl.
# agent.stop is sent by gate.sh, which knows whether the subagent's stop was blocked.
# It also writes down where each session began (hive_use_session_dir) and when it ends.
# Always exits 0 and prints nothing: SessionStart stdout would be added to Claude's context.
source "$(dirname "$0")/lib.sh"
source "$(dirname "$0")/events.sh"
input="$(cat)"
[ -f "$HIVE_TOML" ] || exit 0
command -v jq >/dev/null || exit 0

field() { printf '%s' "$input" | jq -r --arg k "$1" '.[$k] // empty | strings' 2>/dev/null; }

event="$(field hook_event_name | tr -d '\r')"
# First, before the app's time limit for SessionEnd: a claim left behind would shut the next session out.
[ "$event" != SessionEnd ] || hive_session_ended
if [ "$event" = SessionStart ]; then hive_use_session_dir start; else hive_use_session_dir; fi

case "$event" in
  SessionStart)
    hive_event session.start "$(jq -cn --arg s "$(field source)" --arg m "$(field model)" \
      '{} + (if $s != "" then {source: $s} else {} end) + (if $m != "" then {model: $m} else {} end)')"
    ;;
  SessionEnd)
    hive_event session.end "$(jq -cn --arg r "$(field reason)" 'if $r != "" then {reason: $r} else {} end')"
    ;;
  SubagentStart)
    read -r name model level <<< "$(hive_agent_info "$(field agent_type)")"
    hive_event agent.start "$(jq -cn --arg role "$name" --arg model "$model" --arg id "$(field agent_id)" \
      '{role: $role} + (if $model != "" then {model: $model} else {} end) + (if $id != "" then {id: $id} else {} end)')" \
      "$name" "$level"
    ;;
esac
exit 0
