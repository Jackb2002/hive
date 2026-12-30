#!/usr/bin/env bash
# For skills: append one event to .hive/events.jsonl (format: docs/events.md).
#   event.sh <kind> [data-json] [task]
#   e.g. event.sh task.stage '{"from":"building","to":"review"}' T3
# Hooks don't use this: they call hive_event from scripts/events.sh directly.
#
# And keep a task's record in hived (docs/components/handover.md#task-records):
#   event.sh record <brief|report|review|check> [T<n>] [file|-] [role] [level]
# Exit 0: hived saved it. 3: hived can't take it now, so it is kept to send later. 1: it can't
# be saved (one line says why). gate.sh sources this file for hive_record.

# hive_record_url: hived's records route, by hive_post's port and scratch rules. 1: nothing is
# sent for this project. 2: no default port, so keep it to send later.
hive_record_url() {
  local port
  if [ -z "${HIVE_PORT:-}" ]; then
    hive_is_scratch "$PROJECT_DIR" && return 1
    port="${HIVE_DEFAULT_PORT-7473}"
    [ -n "$port" ] || return 2
  else
    port="$HIVE_PORT"
  fi
  [[ "$port" =~ ^[0-9]+$ ]] || return 1
  printf 'http://127.0.0.1:%s/records\n' "$port"
}

# hive_record_send <body file> <url>: 0 saved, 1 hived refused it (its reason on stdout),
# 2 not delivered (hived is down, older than this route, or failing). The body goes through
# stdin: Git Bash garbles non-ASCII text in a Windows program's arguments.
hive_record_send() {
  local reply code
  command -v curl >/dev/null || return 2
  reply="$(curl -q -s -w '\n%{http_code}' --noproxy '*' --connect-timeout 0.25 --max-time 2 \
    -H 'Content-Type: application/json' -H 'Expect:' --data-binary @- "$2" < "$1" 2>/dev/null)"
  code="${reply##*$'\n'}"; reply="${reply%$'\n'*}"
  case "$code" in
    202) return 0 ;;
    200)
      printf '%s' "$reply" | jq -r '.why // "hived did not keep it"' 2>/dev/null | tr -d '\r'
      return 1 ;;
    404 | 405) return 2 ;;
    4??) echo "hived refused it ($code)"; return 1 ;;
    *) return 2 ;;
  esac
}

# The spool: request bodies hived hasn't had yet, in the git common dir (inside .git, so they
# can't be committed). Their text has had nothing removed yet: only its owner may read them.
hive_record_spool() {
  local d
  d="$(hive_git rev-parse --git-common-dir 2>/dev/null)" && [ -n "$d" ] || return 1
  case "$d" in /* | [A-Za-z]:[/\\]*) ;; *) d="$PROJECT_DIR/$d" ;; esac
  printf '%s\n' "$d/hive-hooks/records"
}

# hive_record_keep <body file>: into the spool, whole or not at all. At most 200 files are kept,
# the oldest going first, and none for more than 30 days.
hive_record_keep() (
  umask 077
  dir="$(hive_record_spool)" && mkdir -p "$dir" 2>/dev/null || exit 1
  find "$dir" -type f -mtime +30 -exec rm -f {} + 2>/dev/null
  have=("$dir"/*.json)
  over=$(( ${#have[@]} - 199 ))
  [ "$over" -le 0 ] || rm -f "${have[@]:0:over}"
  # Named by the time first, so that the names' order is the order they were kept in.
  name="$(date +%s)-$$-$RANDOM$RANDOM"
  if cp "$1" "$dir/.tmp-$name" 2>/dev/null && mv "$dir/.tmp-$name" "$dir/$name.json" 2>/dev/null; then
    exit 0
  fi
  rm -f "$dir/.tmp-$name"
  exit 1
)

# hive_record_flush <url>: send what the spool holds, oldest first, five at most. Each is renamed
# while it is being sent, so two at once never send or lose the same one, and deleted only once
# hived has answered for it.
hive_record_flush() (
  dir="$(hive_record_spool)" && [ -d "$dir" ] || exit 0
  # Left behind by a sender that was killed.
  while IFS= read -r f; do
    [ -z "$f" ] || mv "$f" "${f%.sending}" 2>/dev/null
  done < <(find "$dir" -type f -name '*.sending' -mmin +10 2>/dev/null)
  n=0
  for f in "$dir"/*.json; do
    [ -f "$f" ] && [ "$n" -lt 5 ] || break
    mv "$f" "$f.sending" 2>/dev/null || continue
    n=$((n + 1))
    touch "$f.sending" 2>/dev/null
    hive_record_send "$f.sending" "$1" >/dev/null
    if [ $? -eq 2 ]; then
      mv "$f.sending" "$f" 2>/dev/null
      break
    fi
    rm -f "$f.sending"
  done
  exit 0
)

# The most of a text that is sent: hived keeps far less, and reads no more than 4 MB.
HIVE_RECORD_MAX=1000000

# hive_record <kind> [task] [role] [level]: the text on stdin. Returns as `event.sh record`
# exits, and says which in one line. Reads the hook input from $input (session_id) when set.
hive_record() (
  say() { echo "hive: record $1"; }
  umask 077
  [ -f "$HIVE_TOML" ] || { say "not saved: no hive.toml here"; exit 1; }
  command -v jq >/dev/null || { say "not saved: jq is needed"; exit 1; }
  project="$(hive_project_name)" && [ -n "$project" ] || { say "not saved: $hive_name_rule"; exit 1; }
  tmp="$(mktemp -d)" || { say "not saved: no temporary folder"; exit 1; }
  trap 'rm -rf "$tmp"' EXIT
  cat > "$tmp/text" || exit 1
  size="$(wc -c < "$tmp/text" | tr -d ' ')"
  if [ "$size" -gt "$HIVE_RECORD_MAX" ]; then
    # The end of it, from a line start: half a line could be half a secret with its name gone.
    { echo "[hive cut the start of this text before sending it: it was $size bytes]"
      tail -c "$HIVE_RECORD_MAX" "$tmp/text" | LC_ALL=C sed 1d; } > "$tmp/cut" && mv "$tmp/cut" "$tmp/text"
  fi
  session="$(printf '%s' "${input:-}" | jq -r '.session_id // empty | strings | .[0:200]' 2>/dev/null | tr -d '\r')"
  [ -n "$session" ] || session="${CLAUDE_CODE_SESSION_ID:-}"
  branch="$(hive_git symbolic-ref --quiet --short HEAD 2>/dev/null)"
  MSYS2_ARG_CONV_EXCL='*' jq -Rsc --arg project "$project" --arg kind "$1" --arg task "${2:-}" \
    --arg role "${3:-}" --arg level "${4:-}" --arg session "$session" --arg branch "$branch" \
    --arg ts "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
    '{project: $project, kind: $kind, text: ., ts: $ts}
     + (if $task    != "" then {task: $task}       else {} end)
     + (if $role    != "" then {role: $role}       else {} end)
     + (if $level   != "" then {level: $level}     else {} end)
     + (if $session != "" then {session: $session} else {} end)
     + (if $branch  != "" then {branch: $branch}   else {} end)' \
    < "$tmp/text" > "$tmp/body" 2>/dev/null || { say "not saved: the text can't be read"; exit 1; }
  url="$(hive_record_url)"
  case $? in
    0) why="$(hive_record_send "$tmp/body" "$url")"; code=$? ;;
    2) code=2; url="" ;;
    *) say "not saved: hive sends nothing for a scratch project without HIVE_PORT"; exit 1 ;;
  esac
  case "$code" in
    0) say saved; hive_record_flush "$url"; exit 0 ;;
    1) say "not saved: $why"; hive_record_flush "$url"; exit 1 ;;
  esac
  hive_record_keep "$tmp/body" || { say "not saved: hived can't take it, and it can't be kept for later"; exit 1; }
  say "kept to send later: hived can't take it now"
  exit 3
)

# Sourced (gate.sh): the functions above only.
[ "${BASH_SOURCE[0]}" = "$0" ] || return 0

source "$(dirname "$0")/lib.sh"
source "$(dirname "$0")/events.sh"
if [ "${1:-}" = record ]; then
  kind="${2:-}"
  case "$kind" in
    brief | report | review | check) ;;
    *) echo "usage: event.sh record <brief|report|review|check> [T<n>] [file|-] [role] [level]" >&2; exit 1 ;;
  esac
  file="${4:--}"
  if [ "$file" = - ]; then
    hive_record "$kind" "${3:-}" "${5:-}" "${6:-}"
  elif [ -f "$file" ] && [ -r "$file" ]; then
    hive_record "$kind" "${3:-}" "${5:-}" "${6:-}" < "$file"
  else
    echo "hive: record not saved: can't read the file"
    exit 1
  fi
  exit
fi
[ $# -gt 0 ] || { echo "usage: event.sh <kind> [data-json] [task]" >&2; exit 0; }
hive_event "$1" "${2:-}" "" "" "${3:-}"
exit 0
