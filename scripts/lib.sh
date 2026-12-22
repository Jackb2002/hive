#!/usr/bin/env bash
# Shared helpers for hive hook scripts.
PROJECT_DIR="${CLAUDE_PROJECT_DIR:-$PWD}"
HIVE_TOML="$PROJECT_DIR/hive.toml"
HIVE_EVENTS_DIR="$PROJECT_DIR"   # where .hive/events.jsonl goes: hived imports the main checkout's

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

# hive_here: the current folder, spelled one way: physical, and on Windows as C:/x (Git Bash has
# two names for the temp folder, /tmp and /c/.../Temp, and git answers with a third).
hive_here() { pwd -W 2>/dev/null || pwd -P; }

# hive_where <dir>: where <dir> is, in one git call (starting a program is slow on Windows). Sets
#   w_common  the repo's common git dir
#   w_git     this checkout's git dir: the common one in a main checkout, another in a linked worktree
#   w_prefix  <dir> inside the checkout: empty at its top, else `app/`
#   w_top     the checkout's top folder
# Fails, with all four empty, when <dir> isn't in a checkout. Asked about the same folder again, it
# keeps its answer.
w_of=""
hive_where() {
  if [ -n "$1" ] && [ "$1" = "$w_of" ]; then [ -n "$w_common" ]; return; fi
  w_of="$1"
  w_common=""; w_git=""; w_prefix=""; w_top=""
  [ -n "$1" ] && [ -d "$1" ] || return 1
  { IFS= read -r w_common; IFS= read -r w_git; IFS= read -r w_top; IFS= read -r w_prefix; } < <(
    unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE
    cd "$1" >/dev/null 2>&1 || exit
    { IFS= read -r prefix; IFS= read -r top; IFS= read -r gd; IFS= read -r common; } \
      < <(git rev-parse --show-prefix --show-toplevel --absolute-git-dir --git-common-dir 2>/dev/null)
    [ -n "$common" ] || exit
    cd "$common" >/dev/null 2>&1 && common="$(hive_here)" && cd "$gd" >/dev/null 2>&1 && gd="$(hive_here)" \
      && cd "$top" >/dev/null 2>&1 && printf '%s\n' "$common" "$gd" "$(hive_here)" "$prefix")
  [ -n "$w_common" ]
}

# hive_claimed <folder> <store> <own file>: succeeds when another session, not ended, began there.
hive_claimed() {
  local f
  while IFS= read -r f; do
    [ -z "$f" ] || [ "$f" = "$3" ] || return 0
  done < <(grep -lxF -- "$1" "$2"/session-* 2>/dev/null)
  return 1
}

# hive_use_session_dir [start | edit]: point PROJECT_DIR and HIVE_TOML at the session's own copy
# of the project. The desktop app gives a session in a linked worktree the MAIN checkout as
# CLAUDE_PROJECT_DIR; the worktree is only in the hook input ($input), as `cwd`. That follows the
# session's `cd`, so an organiser can be standing in a child's worktree: SessionStart (`start`)
# writes down where each session began, and at which commit, in hive-hooks/session-<id> in the git
# common dir. SessionEnd renames it ended-<id> (hive_session_ended), and a resume renames it back.
#   1. A session that began in a linked worktree keeps it, wherever it has gone since.
#   2. Any other uses the worktree it is in now, unless another session began in that one.
#   3. Else CLAUDE_PROJECT_DIR stands, as it does when that is a linked worktree already.
# With `edit`, the copy that holds the edited file wins.
# Also sets hive_began_at: the commit the session began at, if it is still in the copy it began in.
hive_began_at=""
hive_use_session_dir() {
  local id cwd edited source common prefix env_dir="" here="" began="" at="" store file
  command -v jq >/dev/null || return 0
  hive_where "$PROJECT_DIR" || return 0
  common="$w_common"; prefix="$w_prefix"; store="$common/hive-hooks"
  [ "$w_git" = "$common" ] || { env_dir="${w_top%/}/$prefix"; env_dir="${env_dir%/}"; }
  { IFS= read -r id; IFS= read -r cwd; IFS= read -r edited; IFS= read -r source; } < <(printf '%s' "${input:-}" | jq -r '
    def text: if type == "string" then gsub("[\r\n]"; "") else "" end;
    (.session_id | text | .[0:200] | gsub("[^A-Za-z0-9._-]"; "_") | .[0:100]), (.cwd | text),
    (.tool_input | if type == "object" then .file_path else "" end | text), (.source | text)' 2>/dev/null | tr -d '\r')
  file="$store/session-$id"; [ -n "$id" ] || file=""

  # hive_copy <dir>: sets `copy` to the project's folder in the linked worktree that holds <dir>.
  hive_copy() {
    copy=""
    hive_where "$1" && [ "$w_common" = "$common" ] && [ "$w_git" != "$common" ] || return 1
    copy="${w_top%/}/$prefix"; copy="${copy%/}"
    [ -f "$copy/hive.toml" ] || { copy=""; return 1; }
  }
  local copy=""
  if [ -n "$env_dir" ]; then here="$env_dir"; elif hive_copy "$cwd"; then here="$copy"; fi

  if [ "${1:-}" = start ] && [ -n "$file" ]; then
    if [ ! -e "$file" ] && [ -f "$store/ended-$id" ]; then mv -f "$store/ended-$id" "$file" 2>/dev/null; fi
    if [ ! -e "$file" ]; then
      began="${here:-main}"
      # A new id in a session that was already going (/clear) may be standing anywhere.
      if [ -z "$env_dir" ] && [ -n "$here" ] && [ "$source" != startup ] && hive_claimed "$here" "$store" "$file"; then began=main; fi
      at="$(if [ "$began" != main ]; then PROJECT_DIR="$began"; fi; hive_git rev-parse --verify --quiet HEAD 2>/dev/null)"
      mkdir -p "$store" 2>/dev/null && printf '%s\n' "$began" "$at" 2>/dev/null > "$file"
      find "$store" \( -name 'session-*' -o -name 'ended-*' \) -type f -mtime +30 -exec rm -f {} + 2>/dev/null
    fi
  elif [ "${1:-}" = edit ] && [ -n "$edited" ] && hive_where "$(dirname -- "${edited//\\//}")" && [ "$w_common" = "$common" ]; then
    [ "$w_git" != "$common" ] || return 0   # in the main checkout: it stands
    if [ -f "${w_top%/}/$prefix/hive.toml" ]; then
      PROJECT_DIR="${w_top%/}/$prefix"; PROJECT_DIR="${PROJECT_DIR%/}"; HIVE_TOML="$PROJECT_DIR/hive.toml"; return 0
    fi
  fi

  began=""; at=""
  # Ended, yet still sending hooks: a resume can start before the old process has ended.
  [ -z "$file" ] || [ -f "$file" ] || file="$store/ended-$id"
  if [ -n "$file" ] && [ -f "$file" ]; then { IFS= read -r began; IFS= read -r at; } < "$file"; fi
  if [ -n "$env_dir" ]; then
    [ "$began" != "$env_dir" ] || hive_began_at="$at"
    return 0
  fi
  if [ -n "$began" ] && [ "$began" != main ] && { [ "$began" = "$here" ] || hive_copy "$began"; }; then
    here="$began"
  elif [ -n "$here" ] && hive_claimed "$here" "$store" "$file"; then
    here=""
  fi
  [ "$began" != "${here:-main}" ] || hive_began_at="$at"
  [ -n "$here" ] || return 0
  PROJECT_DIR="$here"; HIVE_TOML="$here/hive.toml"
}

# hive_session_ended: its worktree is free for another session; where it began is kept for a resume.
hive_session_ended() {
  local id f
  hive_where "${CLAUDE_PROJECT_DIR:-$PWD}" || return 0
  id="$(printf '%s' "${input:-}" | jq -r '.session_id | if type == "string" then .[0:200] | gsub("[^A-Za-z0-9._-]"; "_") | .[0:100] else "" end' 2>/dev/null | tr -d '\r')"
  f="$w_common/hive-hooks/session-$id"
  [ -z "$id" ] || [ ! -f "$f" ] || mv -f "$f" "$w_common/hive-hooks/ended-$id" 2>/dev/null
}

# What the gate has checked, in hive-hooks/ in the checkout's git dir: `passed` holds the id of the
# last files that passed (a git tree), when, and the project's folder in the repo. A failure removes
# it and writes `failed` in the same form, so that a new session in the same checkout doesn't take
# the failing commit for somebody else's. A commit of the same files has the same id. A project in a
# subfolder has its own two files (`passed-app_`), as two projects can share a repo.

# hive_files_id: the id of the checkout's files as they are now, uncommitted ones included. Works on
# a copy of the index and writes its objects to a temp folder, so the repo is left as it was.
hive_files_id() (
  hive_where "$PROJECT_DIR" && t="$(mktemp -d)" || exit 1
  trap 'rm -rf "$t"' EXIT
  # cp -p: git compares the index's time with the files' to spot an edit made just after it.
  mkdir "$t/objects" && { [ ! -f "$w_git/index" ] || cp -p "$w_git/index" "$t/index"; } || exit 1
  unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR
  cd "$PROJECT_DIR" || exit 1
  export GIT_INDEX_FILE="$t/index" GIT_OBJECT_DIRECTORY="$t/objects" GIT_ALTERNATE_OBJECT_DIRECTORIES="$w_common/objects"
  # Naming an ignored file, even to leave it out, makes git add fail.
  if git check-ignore -q .hive/events.jsonl; then set -- .; else set -- . ':(exclude).hive/events.jsonl'; fi
  git -c core.splitIndex=false add -A -- "$@" && git -c core.splitIndex=false write-tree
) 2>/dev/null

# hive_note <passed|failed>: the path of that file for the project in PROJECT_DIR. After hive_where.
hive_note() { printf '%s' "$w_git/hive-hooks/$1${w_prefix:+-${w_prefix//\//_}}"; }

# hive_set_result <passed|failed> <id>: how the checks of these files ended. With no id (it couldn't
# be worked out) only forgets the last result.
hive_set_result() {
  hive_where "$PROJECT_DIR" && mkdir -p "$w_git/hive-hooks" 2>/dev/null || return 0
  rm -f "$(hive_note passed)" "$(hive_note failed)"
  [ -z "$2" ] || printf '%s %s %s\n' "$2" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$w_prefix" 2>/dev/null > "$(hive_note "$1")"
}

# hive_result_at <passed|failed> <id>: prints when these files last ended that way; fails if they didn't.
hive_result_at() {
  local id at prefix note
  [ -n "$2" ] && hive_where "$PROJECT_DIR" && note="$(hive_note "$1")" && [ -f "$note" ] || return 1
  read -r id at prefix < "$note"
  [ "$id" = "$2" ] && [ "$prefix" = "$w_prefix" ] && printf '%s\n' "$at"
}

# hive_unchecked_commits: succeeds when the checkout has commits the default branch doesn't, and
# the gate hasn't passed them. Not for a session that hasn't added any since it began,
# unless the gate failed them here. With no
# default branch to compare with, only a linked worktree counts.
hive_unchecked_commits() {
  local id head name ref known=""
  { read -r head; read -r id; } < <(hive_git rev-parse --verify --quiet HEAD 2>/dev/null; hive_git rev-parse --verify --quiet 'HEAD^{tree}' 2>/dev/null)
  [ -n "$id" ] || return 1
  [ "$head" != "$hive_began_at" ] || hive_result_at failed "$id" >/dev/null || return 1
  hive_result_at passed "$id" >/dev/null && return 1
  name="$(hive_git symbolic-ref --quiet --short refs/remotes/origin/HEAD 2>/dev/null)"; name="${name#origin/}"
  for name in "$name" main master; do
    [ -n "$name" ] || continue
    for ref in "refs/heads/$name" "refs/remotes/origin/$name"; do
      hive_git rev-parse --verify --quiet "$ref" >/dev/null 2>&1 || continue
      known=1
      hive_git merge-base --is-ancestor HEAD "$ref" 2>/dev/null && return 1
    done
    [ -z "$known" ] || return 0
  done
  hive_where "$PROJECT_DIR" && [ "$w_git" != "$w_common" ]
}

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
