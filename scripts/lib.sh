#!/usr/bin/env bash
# Shared helpers for hive hook scripts.
PROJECT_DIR="${CLAUDE_PROJECT_DIR:-$PWD}"
HIVE_TOML="$PROJECT_DIR/hive.toml"

# hive_get <key>: value of `key = "value"` or `key = 3` from hive.toml (first match).
# Handles a trailing `# comment`, CRLF line ends and `\"` / `\\` escapes in quoted values.
hive_get() {
  local v
  v="$(sed -n -E \
    -e "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*\"(([^\"\\\\]|\\\\.)*)\"[[:space:]]*(#.*)?\$/Q\1/p" \
    -e "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*([^\"#[:space:]]+)[[:space:]]*(#.*)?\$/U\1/p" \
    "$HIVE_TOML" 2>/dev/null | head -n 1)"
  case "$v" in
    Q*) v="${v#Q}"; v="${v//\\\"/\"}"; v="${v//\\\\/\\}" ;;
    U*) v="${v#U}" ;;
  esac
  printf '%s\n' "$v"
}

# hive_git <args>: git in the project folder. It changes into the folder rather than passing
# `git -C <folder>`: Git Bash on Windows doesn't convert a /c/... argument that holds a quote, so
# git.exe can't find such a folder. GIT_DIR and friends from the caller's environment (a git hook,
# say) are ignored: the answer is always about this project.
hive_git() (
  unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE
  cd "$PROJECT_DIR" >/dev/null 2>&1 && git "$@"
)

# hive_paused_file: path of the pause marker, `hive-paused` in the git common dir (the main
# checkout's .git, so every worktree of the project sees the same state). Empty outside git.
# A relative answer (`.git`) is relative to $PROJECT_DIR.
hive_paused_file() {
  local d
  d="$(hive_git rev-parse --git-common-dir 2>/dev/null)" || return 0
  [ -n "$d" ] || return 0
  case "$d" in /* | [A-Za-z]:[/\\]*) ;; *) d="$PROJECT_DIR/$d" ;; esac
  printf '%s\n' "$d/hive-paused"
}

# hive_paused: succeeds when the project is paused: anything is at the marker's path (a file,
# a directory or a symlink, even a dangling one), as hived counts it. No network call.
hive_paused() {
  local f
  f="$(hive_paused_file)"
  [ -n "$f" ] && { [ -e "$f" ] || [ -L "$f" ]; }
}

# ---- The stop gate's slot (docs/components/hooks.md#one-gate-at-a-time) ----
# hived keeps one queue for the machine; `[checks] max_parallel` slots (1 if unset). Source
# events.sh too (hive_is_scratch, hive_project_name). Fails open: with no queue to ask, the
# caller just runs its checks.
hive_slot_port=""   # the queue's port, once it has answered
hive_slot_id=""     # this gate's entry, while it is queued or holds a slot
hive_slot_beat=""   # the heartbeat's process id
hive_slot_waited="" # set when the person should be told: what happened
hive_slot_notes=""  # lines kept for stderr until the gate exits

# hive_slot_say <text>: at once on a terminal; else kept for the end, so that the stderr of a
# failed gate still starts with the errors (a hook's output is only read when it exits anyway).
hive_slot_say() {
  if [ -t 2 ]; then echo "hive gate: $1" >&2; else hive_slot_notes="${hive_slot_notes}hive gate: $1
"; fi
}

# hive_slot_post <route> <json>: the answer; fails with curl's code unless hived gives a 2xx one.
# The body goes through stdin: Git Bash garbles non-ASCII text in a Windows program's arguments.
hive_slot_post() {
  printf '%s' "$2" | curl -q -s -f --noproxy '*' --connect-timeout 0.25 --max-time 3 \
    -H 'Content-Type: application/json' --data-binary @- \
    "http://127.0.0.1:$hive_slot_port$1" 2>/dev/null
}

hive_ordinal() {
  case "$1" in
    *11 | *12 | *13) echo "${1}th" ;;
    *1) echo "${1}st" ;;
    *2) echo "${1}nd" ;;
    *3) echo "${1}rd" ;;
    *) echo "${1}th" ;;
  esac
}

# hive_slot_release: stop the heartbeat, then give the slot (or the place in line) back.
hive_slot_release() {
  if [ -n "$hive_slot_beat" ]; then
    kill "$hive_slot_beat" 2>/dev/null
    wait "$hive_slot_beat" 2>/dev/null
    hive_slot_beat=""
  fi
  [ -n "$hive_slot_id" ] || return 0
  hive_slot_post /gate/release "{\"id\":\"$hive_slot_id\"}" >/dev/null
  hive_slot_id=""
}

# hive_slot_heartbeat <json>: check in every 2 s until released. When this shell is gone (killed
# gates run no trap), or has run for the hooks' whole timeout (hung checks), it gives the slot
# back itself. Its streams are cut from the hook's: an inherited pipe would hang it.
hive_slot_heartbeat() {
  (
    nap=""
    trap '[ -n "$nap" ] && kill "$nap" 2>/dev/null; exit 0' TERM
    while :; do
      sleep 2 & nap=$!
      wait "$nap"
      if ! kill -0 "$$" 2>/dev/null || [ "$SECONDS" -ge 3600 ]; then
        hive_slot_post /gate/release "{\"id\":\"$hive_slot_id\"}"
        exit 0
      fi
      hive_slot_post /gate "$1"
    done
  ) </dev/null >/dev/null 2>&1 &
  hive_slot_beat=$!
}

# hive_slot_take <session> <agent>: wait for a slot. Returns 1 only if the project was paused
# while waiting; else 0, with or without a slot: no hived, one without the route, one that
# stopped answering, or HIVE_GATE_WAIT seconds (1800) in line all mean "run the checks anyway".
# A gate run by another gate's checks (HIVE_GATE_SLOT) doesn't queue behind it.
hive_slot_take() {
  local port project body limit reply granted position since=null shown=0 answered="" code from=$SECONDS heard=$SECONDS
  command -v curl >/dev/null && command -v jq >/dev/null || return 0
  if [ -n "${HIVE_PORT:-}" ]; then
    port="$HIVE_PORT"
  else
    hive_is_scratch "$PROJECT_DIR" && return 0
    port="${HIVE_DEFAULT_PORT-7473}"
  fi
  [[ "$port" =~ ^[0-9]+$ ]] && [ "${HIVE_GATE_SLOT:-}" != "$port" ] || return 0
  project="$(hive_project_name)"
  if [ $? -eq 3 ]; then
    hive_name_refused=1   # for hive_event
    hive_slot_waited="ran without a slot, and its events are not sent: $hive_name_rule"
    hive_slot_say "$hive_slot_waited"
  fi
  [ -n "$project" ] || return 0
  limit="${HIVE_GATE_WAIT:-}"
  [[ "$limit" =~ ^[0-9]+$ ]] || limit=1800
  hive_slot_port="$port"
  hive_slot_id="$$-$RANDOM$RANDOM-$(date +%s)"
  body="$(MSYS2_ARG_CONV_EXCL='*' jq -cn --arg id "$hive_slot_id" --arg project "$project" \
    --arg branch "$(hive_git symbolic-ref --quiet --short HEAD 2>/dev/null)" \
    --arg session "${1:0:100}" --arg agent "${2:0:100}" --arg max "$(hive_get max_parallel)" \
    '{id: $id, project: $project, max_parallel: $max}
     + (if $branch  != "" then {branch: $branch}   else {} end)
     + (if $session != "" then {session: $session} else {} end)
     + (if $agent   != "" then {agent: $agent}     else {} end)' 2>/dev/null)"
  body="${body%\}}"
  [ -n "$body" ] || { hive_slot_id=""; return 0; }
  trap 'hive_slot_release; printf "%s" "$hive_slot_notes" >&2' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  while :; do
    reply="$(hive_slot_post /gate "$body,\"state\":\"waiting\",\"since\":$since}")"; code=$?
    reply="$(printf '%s' "$reply" \
      | jq -r 'select((.granted | type) == "boolean") | "\(.granted) \(.position) \(.since | numbers // null)"' 2>/dev/null \
      | tr -d '\r')"
    if [[ "$reply" =~ ^(true|false)\ ([0-9]+)\ ([0-9]+|null)$ ]]; then
      granted="${BASH_REMATCH[1]}"; position="${BASH_REMATCH[2]}"; since="${BASH_REMATCH[3]}"
      answered=1; heard=$SECONDS
      if [ "$granted" = true ]; then
        [ -z "$hive_slot_waited" ] || hive_slot_waited="waited $((SECONDS - from))s in the gate queue"
        hive_slot_heartbeat "$body,\"state\":\"running\",\"since\":$since}"
        return 0
      fi
      if [ "$position" != "$shown" ]; then
        shown="$position"
        hive_slot_waited=queued
        hive_slot_say "gate queued, $(hive_ordinal "$position") in line"
      fi
    else
      # Refused, or no such route, from the start: there is no queue here. A timeout (curl's 28)
      # is a busy hived, which may have put this gate in line: try for 10 s. Once in line, hived
      # may be handing over, which can take 15 s: try for 30.
      if [ -z "$answered" ] && [ "$code" -ne 28 ]; then hive_slot_id=""; return 0; fi
      if [ -z "$answered" ] && [ $((SECONDS - heard)) -ge 10 ]; then
        hive_slot_waited="ran without a slot: hived did not answer"
        break
      elif [ $((SECONDS - heard)) -ge 30 ]; then
        hive_slot_waited="ran without a slot: hived stopped answering while this gate was queued"
        break
      fi
    fi
    if [ $((SECONDS - from)) -ge "$limit" ]; then
      hive_slot_waited="ran without a slot: still queued after ${limit}s"
      break
    fi
    sleep 2
    if hive_paused; then
      hive_slot_waited=""
      hive_slot_release
      return 1
    fi
  done
  hive_slot_say "$hive_slot_waited"
  hive_slot_release
  return 0
}
