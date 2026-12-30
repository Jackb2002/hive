#!/usr/bin/env bash
# Stop and SubagentStop: run checks.on_stop before an agent may finish.
# Exit 2 blocks the stop and sends the errors to Claude. Gives up after max_stop_retries blocks.
# Events (docs/events.md): gate.run for each check, needs-you when it gives up, and agent.stop
# for every subagent it lets stop.
# It also keeps records (docs/components/handover.md#task-records): each failed check's output,
# a reviewing agent's last message, and the session's report.
#
# Who is gated:
# - the implementer subagent (SubagentStop with agent_type *implementer): this is the agent doing the work;
# - the main session (Stop), unless background subagents are still running, since their files may be half-written.
# Other subagents (reviewer, tester, explorers) are not gated: the tester's failing tests can be the point.
# While the project is paused (docs/components/hooks.md#pause) nobody is gated.
# It checks the session's own copy of the project (hive_use_session_dir), committed work included,
# and writes down which files passed, for /hive:build (scripts/gate-passed.sh).
# Only hive.toml's max_parallel gates run their checks at once, across the machine
# (docs/components/hooks.md#one-gate-at-a-time).
source "$(dirname "$0")/lib.sh"
source "$(dirname "$0")/events.sh"
source "$(dirname "$0")/event.sh"   # hive_record
input="$(cat)"
[ -f "$HIVE_TOML" ] || exit 0
hive_use_session_dir

git_dir="$(hive_git rev-parse --absolute-git-dir 2>/dev/null)"

# field <name>: a top-level string field of the hook input (empty if missing or no jq).
field() { command -v jq >/dev/null && printf '%s' "$input" | jq -r --arg k "$1" '.[$k] // empty | strings' 2>/dev/null; }

event="$(field hook_event_name)"; [[ "$event" =~ ^[A-Za-z]+$ ]] || event=Stop   # it names a file below

# Keep the last input of each event, so a person can see what Claude Code actually sends.
if [ -n "$git_dir" ]; then
  mkdir -p "$git_dir/hive-hooks" && printf '%s\n' "$input" > "$git_dir/hive-hooks/$event.json"
fi

# The subagent this stop is for, if any: name, model and level.
agent_name=""; agent_model=""; agent_level=""
if [ "$event" = "SubagentStop" ]; then
  read -r agent_name agent_model agent_level <<< "$(hive_agent_info "$(field agent_type)")"
fi

# Task records (docs/components/handover.md#task-records). Saving one never changes what the gate
# does: its output is dropped and it can't end the gate. What feeds it is silenced too (a text
# nobody reads breaks the pipe, and bash says so).
# keep_record <kind> <task> [role] [level]: the text on stdin.
keep_record() { hive_record "$@" >/dev/null 2>&1; return 0; }

# The last message of a stop that is let through: a review from the reviewing agents, and from
# the session itself a report, when it is one (it starts with its task's id and says something).
keep_stop_record() {
  command -v jq >/dev/null || return 0
  local task
  if [ "$event" = "SubagentStop" ]; then
    case "$agent_name" in
      reviewer | tester | designer)
        [ -z "$(field last_assistant_message)" ] || { field last_assistant_message \
          | keep_record review "" "$agent_name" "$agent_level"; } 2>/dev/null ;;
    esac
    return 0
  fi
  [ "$event" = "Stop" ] || return 0
  task="$(printf '%s' "$input" | jq -r '
    .last_assistant_message // "" | strings | select(length >= 200)
    | [splits("\n") | select(test("[^\\s]"))][0] // ""
    | sub("^[\\s#>*_`~-]+"; "") | sub("^1[.)]"; "") | sub("^[\\s#>*_`~-]+"; "")
    | select(test("^T[0-9]+([^0-9A-Za-z]|$)")) | capture("^(?<t>T[0-9]+)").t' 2>/dev/null | tr -d '\r')"
  [ -z "$task" ] || { field last_assistant_message | keep_record report "$task"; } 2>/dev/null
}

# allow: let the agent stop. A subagent that stops sends agent.stop.
allow() {
  if [ "$event" = "SubagentStop" ]; then
    hive_event agent.stop "$(jq -cn --arg role "$agent_name" --arg model "$agent_model" --arg id "$(field agent_id)" \
      '{role: $role} + (if $model != "" then {model: $model} else {} end) + (if $id != "" then {id: $id} else {} end)' 2>/dev/null)" \
      "$agent_name" "$agent_level"
  fi
  keep_stop_record
  exit 0
}

# Paused (/hive:pause, or the Pause button): no checks, every stop goes through.
paused() {
  echo "hive gate: paused (/hive:resume to turn checks back on); skipping on_stop." >&2
  allow
}
if hive_paused; then paused; fi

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

# Nothing changed in the working tree (hive's own event log doesn't count), and no commits of its
# own that haven't passed: nothing to check.
if [ -z "$(hive_git status --porcelain -- . ':(exclude).hive/events.jsonl' 2>/dev/null)" ] && ! hive_unchecked_commits; then
  allow
fi

cmd="$(hive_get on_stop)"
[ -n "$cmd" ] || allow
max="$(hive_get max_stop_retries)"; [[ "$max" =~ ^[0-9]+$ ]] || max=3

# The retry counter: one file per session (and subagent). Ids are cut to 100 bytes of
# [A-Za-z0-9._-] so the name is always a valid file name. Where TMPDIR can't hold it, it goes in
# the git dir; where neither can, the gate lets the stop through rather than block forever.
safe_id() { printf '%s' "$1" | LC_ALL=C tr -c 'A-Za-z0-9._-' '_' | LC_ALL=C cut -c1-100; }
session="$(safe_id "$(field session_id)")"; agent="$(safe_id "$(field agent_id)")"
name="hive-gate-${session:-unknown}${agent:+-$agent}"
tmp="${TMPDIR:-/tmp}"; tmp="${tmp%/}"
counter="$tmp/$name"
if [ -d "$counter" ] || { [ -e "$counter" ] && [ ! -w "$counter" ]; } || { [ ! -e "$counter" ] && [ ! -w "$tmp" ]; }; then
  counter="$git_dir/hive-hooks/$name"
fi

prev="$(cat "$counter" 2>/dev/null)"; [[ "$prev" =~ ^[0-9]+$ ]] || prev=0   # never evaluate its contents
tries=$(( prev + 1 ))

# One of the machine's slots first (after every skip, so only real runs queue).
hive_slot_take "$session" "$agent_name" || paused
# No traps while the checks run: bash would hold a signal back until they end, slot and all.
# Killed here, the gate goes at once and its heartbeat gives the slot back.
trap - EXIT INT TERM
started=$(date +%s)
passed=""
files_id="$(hive_files_id)"   # before the checks: a file changed while they run hasn't passed
out="$(cd "$PROJECT_DIR" && HIVE_GATE_SLOT="${hive_slot_port:-${HIVE_GATE_SLOT:-}}" bash -c "$cmd" 2>&1)" && passed=1
hive_slot_release
trap 'printf "%s" "$hive_slot_notes" >&2' EXIT
if [ -n "$passed" ]; then
  rm -f "$counter"
  hive_set_result passed "$files_id"
  gate_event pass "$tries"
  # Hook output isn't shown while it waits, so say afterwards that it did.
  if [ -n "$hive_slot_waited" ]; then
    jq -cn --arg m "hive gate: $hive_slot_waited; checks passed." '{systemMessage: $m}'
  fi
  allow
fi

hive_set_result failed "$files_id"   # an earlier pass of the same files doesn't count any more
gate_event fail "$tries"
{ printf '%s\n' "${out:-(the check printed nothing)}" \
  | keep_record check "" "$agent_name" "$agent_level"; } 2>/dev/null
if ! { printf '%s\n' "$tries" > "$counter"; } 2>/dev/null; then
  echo "hive gate: checks failed, but the retry count can't be saved ($counter); letting the stop through." >&2
  allow
fi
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
