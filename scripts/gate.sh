#!/usr/bin/env bash
# Stop and SubagentStop: run checks.on_stop before an agent may finish.
# Exit 2 blocks the stop and sends the errors to Claude. Gives up after max_stop_retries blocks.
# Events (docs/events.md): gate.run for each check, needs-you when it gives up, and agent.stop
# for every subagent it lets stop.
#
# Who is gated:
# - the implementer subagent (SubagentStop with agent_type *implementer): this is the agent doing the work;
# - the main session (Stop), unless background subagents are still running, since their files may be half-written.
# Other subagents (reviewer, tester, explorers) are not gated: the tester's failing tests can be the point.
source "$(dirname "$0")/lib.sh"
source "$(dirname "$0")/events.sh"
input="$(cat)"
[ -f "$HIVE_TOML" ] || exit 0

git_dir="$(git -C "$PROJECT_DIR" rev-parse --absolute-git-dir 2>/dev/null)"

# field <name>: a top-level string field of the hook input (empty if missing or no jq).
field() { command -v jq >/dev/null && printf '%s' "$input" | jq -r --arg k "$1" '.[$k] // empty | strings' 2>/dev/null; }

event="$(field hook_event_name)"; event="${event:-Stop}"

# Keep the last input of each event, so a person can see what Claude Code actually sends.
if [ -n "$git_dir" ]; then
  mkdir -p "$git_dir/hive-hooks" && printf '%s\n' "$input" > "$git_dir/hive-hooks/$event.json"
fi

# The subagent this stop is for, if any: name, model and level.
agent_name=""; agent_model=""; agent_level=""
if [ "$event" = "SubagentStop" ]; then
  read -r agent_name agent_model agent_level <<< "$(hive_agent_info "$(field agent_type)")"
fi

# allow: let the agent stop. A subagent that stops sends agent.stop.
allow() {
  if [ "$event" = "SubagentStop" ]; then
    hive_event agent.stop "$(jq -cn --arg role "$agent_name" --arg model "$agent_model" --arg id "$(field agent_id)" \
      '{role: $role} + (if $model != "" then {model: $model} else {} end) + (if $id != "" then {id: $id} else {} end)' 2>/dev/null)" \
      "$agent_name" "$agent_level"
  fi
  exit 0
}

# gate_event <pass|fail> <attempt>: one gate.run event.
gate_event() {
  hive_event gate.run "{\"result\":\"$1\",\"attempt\":$2,\"max\":$max,\"seconds\":$(( $(date +%s) - started ))}" \
    "$agent_name" "$agent_level"
}

if [ "$event" = "SubagentStop" ]; then
  case "$agent_name" in
    *implementer) ;;
    *) allow ;;
  esac
else
  # Main session: background subagents still running (Claude Code lists them in background_tasks).
  running="$(command -v jq >/dev/null && printf '%s' "$input" \
    | jq '[.background_tasks // [] | .[] | select(.type == "subagent")] | length' 2>/dev/null)"
  if [ "${running:-0}" -gt 0 ]; then
    echo "hive gate: skipped while $running background agent(s) are still running." >&2
    allow
  fi
  # Fallback where background_tasks is missing: /hive:review and /hive:build create this marker
  # around their agents. Older than 60 minutes means a crashed run left it behind.
  marker="$git_dir/hive-agents-running"
  if [ -n "$git_dir" ] && [ -f "$marker" ] && [ -z "$(find "$marker" -mmin +60 2>/dev/null)" ]; then
    echo "hive gate: skipped while hive agents are running." >&2
    allow
  fi
fi

# Nothing changed in the working tree: nothing to check. hive's own event log doesn't count.
if [ -z "$(git -C "$PROJECT_DIR" status --porcelain -- . ':(exclude).hive/events.jsonl' 2>/dev/null)" ]; then
  allow
fi

cmd="$(hive_get on_stop)"
[ -n "$cmd" ] || allow
max="$(hive_get max_stop_retries)"; [[ "$max" =~ ^[0-9]+$ ]] || max=3

session="$(field session_id)"; agent="$(field agent_id)"
session="${session:0:100}"; agent="${agent:0:100}"; session="${session//\//_}"; agent="${agent//\//_}"   # keep the counter file name sane
counter="${TMPDIR:-/tmp}/hive-gate-${session:-unknown}${agent:+-$agent}"

tries=$(( $(cat "$counter" 2>/dev/null || echo 0) + 1 ))
started=$(date +%s)
if out="$(cd "$PROJECT_DIR" && bash -c "$cmd" 2>&1)"; then
  rm -f "$counter"
  gate_event pass "$tries"
  allow
fi

gate_event fail "$tries"
echo "$tries" > "$counter"
if [ "$tries" -gt "$max" ]; then
  rm -f "$counter"
  hive_event needs-you '{"reason":"gate-exhausted"}' "$agent_name" "$agent_level"
  echo "hive gate: still failing after $max attempts; stopping so a person can look." >&2
  allow
fi

echo "hive gate failed (attempt $tries of $max): $cmd" >&2
echo "$out" | tail -n 60 >&2
echo "Fix these before finishing. Don't weaken or delete tests." >&2
exit 2
