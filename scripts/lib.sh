#!/usr/bin/env bash
# Shared helpers for hive hook scripts.
PROJECT_DIR="${CLAUDE_PROJECT_DIR:-$PWD}"
HIVE_TOML="$PROJECT_DIR/hive.toml"

# hive_get <key>: value of `key = "value"` or `key = 3` from hive.toml (first match).
hive_get() {
  sed -n -E "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*\"?([^\"]*)\"?[[:space:]]*$/\1/p" "$HIVE_TOML" | head -n 1
}

# ---- Events (docs/events.md) ------------------------------------------------
# Until hived exists, events are appended to .hive/events.jsonl, one JSON object per line.
# The file is a local log: it's added to the repo's .git/info/exclude, never committed.
EVENTS_FILE="$PROJECT_DIR/.hive/events.jsonl"

# agent_level <agent>: lead / senior / junior, from the `model:` line of the plugin's agent file.
agent_level() {
  local name="${1##*:}" model=""
  [ -n "$name" ] && model="$(sed -n -E 's/^model:[[:space:]]*([a-z]+).*/\1/p' \
    "${CLAUDE_PLUGIN_ROOT:-$(dirname "$0")/..}/agents/$name.md" 2>/dev/null | head -n 1)"
  case "$model" in opus) echo lead ;; sonnet) echo senior ;; haiku) echo junior ;; esac
}

# branch_task <branch>: the board task whose owner is this branch (empty if none).
branch_task() {
  [ -n "$1" ] && [ -f "$PROJECT_DIR/.hive/board.md" ] || return 0
  awk -v b="$1" '/^## T[0-9]+:/ { t = $2; sub(":", "", t) }
    $0 ~ "^- owner:[[:space:]]*" b "[[:space:]]*$" { print t; exit }' "$PROJECT_DIR/.hive/board.md"
}

# hive_event <kind> [data-json] [agent] [session] [task]: append one event. Never fails the caller.
# Needs jq to build the JSON; without it, does nothing.
hive_event() {
  [ -f "$HIVE_TOML" ] && command -v jq >/dev/null || return 0
  local kind="$1" data="${2:-}" agent="${3:-}" session="${4:-}" task="${5:-}" branch level
  branch="$(git -C "$PROJECT_DIR" branch --show-current 2>/dev/null)"
  [ -n "$task" ] || task="$(branch_task "$branch")"
  level="$(agent_level "$agent")"
  mkdir -p "$(dirname "$EVENTS_FILE")" || return 0
  events_exclude
  jq -cn --arg ts "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg project "$(hive_get name)" \
    --arg kind "$kind" --arg task "$task" --arg agent "${agent##*:}" --arg level "$level" \
    --arg session "$session" --arg branch "$branch" --argjson data "${data:-null}" \
    '{ts: $ts, project: $project, kind: $kind, task: $task, agent: $agent, level: $level,
      session: $session, branch: $branch, data: $data}
     | with_entries(select(.value != "" and .value != null))' \
    >> "$EVENTS_FILE" 2>/dev/null || true
}

# events_exclude: keep .hive/events.jsonl out of git status, once per repo.
events_exclude() {
  local common exclude
  common="$(git -C "$PROJECT_DIR" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || return 0
  exclude="$common/info/exclude"
  grep -qxF '.hive/events.jsonl' "$exclude" 2>/dev/null && return 0
  mkdir -p "$common/info" && echo '.hive/events.jsonl' >> "$exclude"
}
