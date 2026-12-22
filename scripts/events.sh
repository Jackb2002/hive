#!/usr/bin/env bash
# Event helper, sourced by the hook scripts after lib.sh. Format: docs/events.md.
# hive_event sends one event to hived, or appends it to .hive/events.jsonl when hived can't take
# it. It never fails the hook: on any problem (no hive.toml, no jq, unwritable file) it skips the
# event and returns 0. A project name it refuses (see hive_project_name) is also said on stderr.
# It reads the hook input from $input (session_id) when the caller has set it.

hive_name_rule='write [project] name in hive.toml as name = "..." with no double quote in it.'

# hive_project_name: `name` from the [project] table of hive.toml, the same name hived reads
# (hived/src/mcp/project.rs): the text between double quotes, escapes left as written. A name
# hived can't read whole (one with a `"` in it, or not in double quotes) is refused: nothing is
# printed and it returns 3, rather than a name cut short.
hive_project_name() {
  LC_ALL=C awk 'NR == 1 { sub(/^\357\273\277/, "") }
    /^[[:space:]]*\[/ { in_p = ($0 ~ /^[[:space:]]*\[project\]/) }
    in_p && /^[[:space:]]*name[[:space:]]*=/ {
      sub(/^[^=]*=[[:space:]]*/, "")
      if ($0 !~ /^"[^"]*"[[:space:]]*(#.*)?$/) exit 3
      sub(/^"/, ""); sub(/".*/, "")
      # An odd number of backslashes at the end: that quote was escaped, not the closing one.
      for (rest = $0; sub(/\\$/, "", rest); ) odd = !odd
      if (odd) exit 3
      print; exit
    }' "$HIVE_TOML" 2>/dev/null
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

# hive_is_scratch <dir>: succeeds when <dir> (resolved physically) is under the system temp folder
# ($TMPDIR, /tmp, /var/folders, /var/tmp, and their /private forms on macOS) or has a path
# component named `scratchpad`. Compared on path-component boundaries, so /tmpfoo is not scratch.
hive_is_scratch() {
  local dir t tmp
  dir="$(cd "$1" 2>/dev/null && pwd -P)" || dir="$1"
  dir="${dir%/}/"
  [[ "$dir" == */scratchpad/* ]] && return 0
  tmp="${TMPDIR:-}"
  [ -n "$tmp" ] && tmp="$(cd "$tmp" 2>/dev/null && pwd -P)"
  for t in "$tmp" /tmp /private/tmp /var/folders /private/var/folders /var/tmp /private/var/tmp; do
    [ -n "$t" ] && [ "$t" != / ] || continue
    [[ "$dir" == "${t%/}/"* ]] && return 0
  done
  # Git Bash on Windows spells one folder both /tmp and /c/.../Temp: compare the Windows forms,
  # ignoring case. One cygpath call for all of them: starting a program is slow there.
  command -v cygpath >/dev/null 2>&1 || return 1
  local -a forms win
  forms=("$dir" /tmp); [ -n "$tmp" ] && forms+=("$tmp")
  mapfile -t win < <(cygpath -m -l "${forms[@]}" 2>/dev/null)
  [ "${#win[@]}" -eq "${#forms[@]}" ] || return 1
  (
    shopt -s nocasematch
    for t in "${win[@]:1}"; do [[ "${win[0]%/}/" == "${t%/}/"* ]] && exit 0; done
    exit 1
  )
}

# hive_post <event-json>: send one event to hived (POST /events on 127.0.0.1, port $HIVE_PORT,
# default 7473). Succeeds only on a 2xx answer. Never slow: a refused connection fails at once,
# connecting gives up after 0.25 s and the whole request after 1 s; no retries. ~/.curlrc and
# proxy settings are ignored, so the request always goes straight to localhost.
# Scratch projects (see hive_is_scratch) are not sent, so they stay out of the live hived's
# projects list: hive_post fails and the event goes to the file. Setting HIVE_PORT (non-empty)
# explicitly overrides that. HIVE_DEFAULT_PORT replaces only the 7473 default (tests use it to
# aim at a dummy listener); it does not count as setting HIVE_PORT. HIVE_DEFAULT_PORT set but
# empty means no default at all: nothing is POSTed and the event goes to the file.
hive_post() {
  local port code
  if [ -z "${HIVE_PORT:-}" ]; then
    hive_is_scratch "$PROJECT_DIR" && return 1
    port="${HIVE_DEFAULT_PORT-7473}"   # set but empty: no default, so no POST (the event goes to the file)
  else
    port="$HIVE_PORT"
  fi
  [[ "$port" =~ ^[0-9]+$ ]] || return 1
  command -v curl >/dev/null || return 1
  # The body goes through stdin, as in hive_slot_post: Git Bash garbles non-ASCII arguments.
  code="$(printf '%s' "$1" | curl -q -s -o /dev/null -w '%{http_code}' --noproxy '*' \
    --connect-timeout 0.25 --max-time 1 \
    -H 'Content-Type: application/json' --data-binary @- \
    "http://127.0.0.1:$port/events" 2>/dev/null)"
  [[ "$code" == 2?? ]]
}

# hive_event <kind> [data-json] [agent] [level] [task]
# Sends the event to hived; if that fails (hived not running, refused, slow), appends it to
# .hive/events.jsonl instead, for hived to import later.
# With no task given, none is sent: the board lives only in hived, which fills `task` from the
# open claim on the event's `branch`. An event that goes to the file has no task, which is fine.
hive_event() {
  (
    [ -f "$HIVE_TOML" ] || exit 0
    command -v jq >/dev/null || exit 0
    project="$(hive_project_name)" || exit   # 3: refused, said below
    [ -n "$project" ] || exit 0
    # Cut to 200 characters here, so a huge session_id can't overflow jq's argument limit below.
    # jq does the cut: bash counts bytes without a UTF-8 locale, and UTF-16 units on Windows.
    session="$(printf '%s' "${input:-}" | jq -r '.session_id // empty | strings | .[0:200]' 2>/dev/null)"
    branch="$(hive_git symbolic-ref --quiet --short HEAD 2>/dev/null)"
    task="${5:-}"
    # MSYS2_ARG_CONV_EXCL: else Git Bash rewrites a name that starts with / as a Windows path.
    line="$(MSYS2_ARG_CONV_EXCL='*' jq -cn \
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
    hive_post "$line" && exit 0
    mkdir -p "$HIVE_EVENTS_DIR/.hive" 2>/dev/null || exit 0
    # A write that fails partway (disk full) is cut back off, so no half line is left for the
    # next event to be glued onto. XFSZ ignored: past a file-size limit the write fails instead.
    f="$HIVE_EVENTS_DIR/.hive/events.jsonl"; size=0
    [ -f "$f" ] && size="$(wc -c < "$f" | tr -d ' ')"
    trap '' XFSZ
    printf '%s\n' "$line" >> "$f" && exit 0
    [ -f "$f" ] && [[ "$size" =~ ^[0-9]+$ ]] && dd if=/dev/null of="$f" bs=1 seek="$size" count=0
  ) 2>/dev/null
  # A gate that has said it already (hive_slot_take) doesn't say it again above its errors.
  [ $? -ne 3 ] || [ -n "${hive_name_refused:-}" ] || echo "hive: event not sent: $hive_name_rule" >&2
  return 0
}
