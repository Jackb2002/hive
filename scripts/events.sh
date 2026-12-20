#!/usr/bin/env bash
# Event helper, sourced by the hook scripts after lib.sh. Format: docs/events.md.
# hive_event appends one line to .hive/events.jsonl. It never fails the hook: on any problem
# (no hive.toml, no jq, unwritable file) it skips the event and returns 0.
# It reads the hook input from $input (session_id) when the caller has set it.

# hive_project_name: `name` from the [project] table of hive.toml.
hive_project_name() {
  awk -F'"' '/^[[:space:]]*\[/ { in_p = ($0 ~ /^[[:space:]]*\[project\]/) }
             in_p && /^[[:space:]]*name[[:space:]]*=/ { print $2; exit }' "$HIVE_TOML" 2>/dev/null
}

# hive_agent_info <agent_type>: prints "<name> <model> <level>" for hive's own agents
# (agents/<name>.md in this plugin), "<name>" alone for any other agent.
hive_agent_info() {
  local name="${1##*:}" file model level=""
  file="$(dirname "${BASH_SOURCE[0]}")/../agents/$name.md"
  model="$(awk 'NR == 1 && /^---$/ { fm = 1; next } fm && /^---$/ { exit }
                fm && /^model:/ { print $2; exit }' "$file" 2>/dev/null)"
  case "$model" in
    opus*) level=lead ;; sonnet*) level=senior ;; haiku*) level=junior ;;
  esac
  echo "$name${model:+ $model}${level:+ $level}"
}

# hive_branch_task <branch>: the board task whose `owner:` is this branch (empty if none).
hive_branch_task() {
  [ -n "$1" ] && [ -f "$PROJECT_DIR/.hive/board.md" ] || return 0
  awk -v b="$1" '/^## T[0-9]+:/ { t = $2; sub(":", "", t) }
    $0 ~ "^- owner:[[:space:]]*" b "[[:space:]]*$" { print t; exit }' "$PROJECT_DIR/.hive/board.md"
}

# hive_event <kind> [data-json] [agent] [level] [task]
# task defaults to the board task owned by the current branch.
hive_event() {
  (
    [ -f "$HIVE_TOML" ] || exit 0
    command -v jq >/dev/null || exit 0
    project="$(hive_project_name)"
    [ -n "$project" ] || exit 0
    session="$(printf '%s' "${input:-}" | jq -r '.session_id // empty | strings' 2>/dev/null)"
    branch="$(git -C "$PROJECT_DIR" symbolic-ref --quiet --short HEAD 2>/dev/null)"
    task="${5:-$(hive_branch_task "$branch")}"
    line="$(jq -cn \
      --arg ts "$(date -u +%Y-%m-%dT%H:%M:%SZ)" --arg project "$project" --arg kind "$1" --arg task "$task" \
      --arg agent "${3:-}" --arg level "${4:-}" --arg session "$session" --arg branch "$branch" \
      --argjson data "${2:-null}" \
      '{ts: $ts, project: $project, kind: $kind}
       + (if $task    != "" then {task: $task}       else {} end)
       + (if $agent   != "" then {agent: $agent}     else {} end)
       + (if $level   != "" then {level: $level}     else {} end)
       + (if $session != "" then {session: $session} else {} end)
       + (if $branch  != "" then {branch: $branch}   else {} end)
       + (if $data != null and $data != {} then {data: $data} else {} end)' 2>/dev/null)" || exit 0
    [ -n "$line" ] || exit 0
    mkdir -p "$PROJECT_DIR/.hive" 2>/dev/null && printf '%s\n' "$line" >> "$PROJECT_DIR/.hive/events.jsonl"
  ) 2>/dev/null
  return 0
}
