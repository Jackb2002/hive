#!/usr/bin/env bash
# Edge cases of the task records' hook side (T49, docs/components/handover.md#task-records):
#   HIVE_TEST_PART=hooks  hived down, answering 404 or 500, silent, or never answering; a full
#                         unsent folder; a folder that is a file; two flushes at once; a damaged
#                         and a stale unsent file; a scratch project; an over-long text.
#   HIVE_TEST_PART=gate   saving a record never changes what the stop gate does: its exit code,
#                         stdout and stderr against the same gate without records, for pass,
#                         fail, exhausted, paused, and subagent stops; the report and review
#                         rules when hived is up; and the time a hung hived can add.
# Run by hived/tests/task_records_hooks_edges.rs, which starts the dummy servers and passes their
# ports (HIVE_TEST_DOWN, _REC, _404, _500, _HANG, _SILENT).
# Starts its own hived (HIVE_TEST_PORT) on its own database. Never touches ~/.hive or port 7473.
# Written for bash 3.2 (macOS) and Git Bash: no associative arrays, no mapfile, no bash 4 syntax.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"
fail=0
ok()  { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; fail=1; }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (wanted '$3', got '$2')"; fi; }

part="${HIVE_TEST_PART:-hooks}"
hived="${HIVED:-$here/../hived/target/debug/hived}"
[ -x "$hived" ] || hived="$hived.exe"
[ -x "$hived" ] || { echo "FAIL: no hived at $hived"; exit 1; }

port="${HIVE_TEST_PORT:?}"; down="${HIVE_TEST_DOWN:?}"; rec="${HIVE_TEST_REC:?}"; recdir="${HIVE_TEST_REC_DIR:?}"
for p in "$port" "$down" "$rec"; do [ "$p" != 7473 ] || { echo "refusing to run on 7473, the live hive" >&2; exit 2; }; done
p404="${HIVE_TEST_404:?}"; p500="${HIVE_TEST_500:?}"; hang="${HIVE_TEST_HANG:?}"; silent="${HIVE_TEST_SILENT:?}"

work="$(cd "$(mktemp -d)" && pwd -P)"
server=""
stop_server() { [ -z "$server" ] || { kill "$server" 2>/dev/null; wait "$server" 2>/dev/null; }; server=""; }
trap 'stop_server; rm -rf "$work"' EXIT
export HIVE_DB="$work/db/hive.db" TMPDIR="$work/tmp"
unset CLAUDE_PROJECT_DIR CLAUDE_CODE_SESSION_ID HIVE_DEFAULT_PORT HIVE_GATE_SLOT
# Every hived this script starts, and every hook call that doesn't name a port, uses this one: never 7473.
export HIVE_PORT="$port"
mkdir -p "$work/tmp" "$work/db"
g() { git -c user.email=t@t -c user.name=t -c core.autocrlf=false "$@"; }

# Made up, and put together here so that no scanner takes this file for a leak.
secret="ghp""_0123456789abcdefghij"
long="$(printf 'and it was checked, with words to spare. %.0s' $(seq 8))"

# A project: a repo with hive.toml; $1 folder, $2 the on_stop command (no double quotes in it).
mkproj() {
  mkdir -p "$1"; cd "$1" || exit 1
  g init -q -b main .
  printf '.claude/\n.hive/\n' > .gitignore
  printf '[project]\nname = "records"\n\n[checks]\non_stop = "%s"\nmax_stop_retries = 1\n' "$2" > hive.toml
  g add -A; g commit -qm init
}

start_server() {
  "$hived" > "$work/hived.log" 2>&1 &
  server=$!
  for _ in $(seq 100); do
    curl -q -s -o /dev/null --noproxy '*' "http://127.0.0.1:$port/api/build" && return 0
    sleep 0.1
  done
  echo "FAIL: hived didn't start"; cat "$work/hived.log"; exit 1
}
api() { curl -q -s --noproxy '*' -H "X-Hive-Token: $(cat "$work/db/token")" "http://127.0.0.1:$port$1" | tr -d '\r'; }
count() { api "/api/projects/records/records?kind=$1" | jq -r .total | tr -d '\r'; }
recs() { ls "$recdir"/*.req 2>/dev/null | wc -l | tr -d ' '; }

# The board: T1 claimed by t1-wt, in the project at $1.
board() {
  local init='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}'
  local ready='{"jsonrpc":"2.0","method":"notifications/initialized"}'
  # One request at a time: hived answers requests in any order, so each call gets its own run.
  { printf '%s\n' "$init" "$ready" '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add_task","arguments":{"title":"Sample"}}}'; } \
    | (cd "$1" && HIVE_DB="$HIVE_DB" "$hived" --mcp) > "$work/mcp.log" 2>/dev/null
  { printf '%s\n' "$init" "$ready" '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"claim_task","arguments":{"id":"T1","agent":"implementer","level":"senior","branch":"t1-wt"}}}'; } \
    | (cd "$1" && HIVE_DB="$HIVE_DB" "$hived" --mcp) >> "$work/mcp.log" 2>/dev/null
  grep '"id":3[,}]' "$work/mcp.log" | grep -q '"isError":false' || { echo "FAIL: couldn't set the board up"; cat "$work/mcp.log"; exit 1; }
}

# ---------- part: hooks ----------

if [ "$part" = hooks ]; then
  main="$work/proj"; wt="$main/.claude/worktrees/t1"
  mkproj "$main" "test ! -e broken"
  g worktree add -q "$wt" -b t1-wt
  board "$main"
  spool="$main/.git/hive-hooks/records"
  rec_url="http://127.0.0.1:$rec/records"
  start_server

  # hived down, a 404, a 500, nothing at all, and a hung one: each is kept, and nothing fails.
  cd "$wt" || exit 1
  say="$(printf 'brief one\n' | HIVE_PORT=$down bash "$here/event.sh" record brief T1 -)"; rc=$?
  check "hived down: exit 3, and the record is kept" "$rc/$say" "3/hive: record kept to send later: hived can't take it now"
  printf 'brief two\n' | HIVE_PORT=$p404 bash "$here/event.sh" record brief T1 - >/dev/null; check "a 404 (an older hived) keeps it" $? 3
  printf 'brief three\n' | HIVE_PORT=$p500 bash "$here/event.sh" record brief T1 - >/dev/null; check "a 500 keeps it" $? 3
  printf 'brief four\n' | HIVE_PORT=$silent bash "$here/event.sh" record brief T1 - >/dev/null; check "a hived that closes without answering keeps it" $? 3
  began=$SECONDS
  printf 'brief five\n' | HIVE_PORT=$hang bash "$here/event.sh" record brief T1 - >/dev/null; rc=$?
  took=$((SECONDS - began))
  check "a hived that never answers keeps it" "$rc" 3
  [ "$took" -lt 6 ] && ok "and gives up in $took s" || bad "a hung hived held the record for $took s"
  check "five are kept" "$(ls "$spool" | wc -l | tr -d ' ')" 5

  # A full folder: the oldest goes, and it stays at 200. The five kept above wait in $work/kept.
  mkdir -p "$work/kept"
  mv "$spool"/*.json "$work/kept/" 2>/dev/null
  for i in $(seq 1 200); do : > "$spool/0000000001-$(printf %04d "$i").json"; done
  printf 'over the limit\n' | HIVE_PORT=$down bash "$here/event.sh" record brief T1 - >/dev/null
  check "a full folder still holds 200" "$(ls "$spool" | wc -l | tr -d ' ')" 200
  [ -e "$spool/0000000001-0001.json" ] && bad "the oldest wasn't the one dropped" || ok "the oldest is dropped first"
  mkdir -p "$work/fake"
  mv "$spool"/*.json "$work/fake/" 2>/dev/null
  mv "$work/kept"/*.json "$spool/" 2>/dev/null
  check "the five kept are back in the folder" "$(ls "$spool" | wc -l | tr -d ' ')" 5

  # A folder that is a file: nothing can be kept, and that is a failure of the record only.
  mv "$spool" "$work/spool.aside" 2>/dev/null || mkdir -p "$work/spool.aside"
  : > "$spool"
  say="$(printf 'no room\n' | HIVE_PORT=$down bash "$here/event.sh" record brief T1 -)"; rc=$?
  check "a folder that can't be made: exit 1, with the reason" "$rc/$say" "1/hive: record not saved: hived can't take it, and it can't be kept for later"
  rm -f "$spool"; mv "$work/spool.aside" "$spool" 2>/dev/null || mkdir -p "$spool"

  # Hived back: the first save sends the five kept, oldest first, and empties the folder.
  before="$(recs)"
  say="$(printf 'brief six\n' | HIVE_PORT=$rec bash "$here/event.sh" record brief T1 -)"; rc=$?
  check "saved to a hived that answers" "$rc/$say" "0/hive: record saved"
  check "and the five kept were sent with it" "$(( $(recs) - before ))" 6
  check "the folder is empty" "$(ls "$spool" | wc -l | tr -d ' ')" 0
  check "every sent body was a /records post" "$(for f in "$recdir"/*.req; do head -n 1 "$f"; done | sort -u)" "/records"

  # Two flushes at once: each kept body is sent once.
  rm -f "$spool"/*.json
  for i in 1 2 3 4 5 6 7 8 9 10; do
    jq -cn --arg t "flush-$i" '{project: "records", kind: "brief", task: "T1", text: $t}' > "$spool/0000000100-$i.json"
  done
  (
    cd "$main" || exit 1
    for k in 1 2 3 4; do
      ( source "$here/lib.sh"; source "$here/events.sh"; source "$here/event.sh"; hive_record_flush "$rec_url" ) &
    done
    wait
  )
  sent="$(grep -ho 'flush-[0-9]*"' "$recdir"/*.req 2>/dev/null | sort)"
  check "two flushes at once send each body once" "$(printf '%s\n' "$sent" | grep -c .)/$(printf '%s\n' "$sent" | sort -u | grep -c .)" "10/10"
  check "and the folder is empty after them" "$(ls "$spool" | wc -l | tr -d ' ')" 0

  # A name in the folder that isn't a file (another flush took it, say) must not stop the flush:
  # the valid record after it is still sent.
  mkdir "$spool/0000000150-taken.json"
  jq -cn '{project: "records", kind: "brief", task: "T1", text: "after-the-taken-one"}' > "$spool/0000000151-next.json"
  (cd "$main" && source "$here/lib.sh" && source "$here/events.sh" && source "$here/event.sh" && hive_record_flush "$rec_url")
  check "a flush goes on past a name it can't take" "$(grep -l 'after-the-taken-one' "$recdir"/*.req 2>/dev/null | wc -l | tr -d ' ')" 1
  rmdir "$spool/0000000150-taken.json"
  rm -f "$spool/0000000151-next.json"

  # A file hived fails on is passed over and kept; a hived that can't be reached stops the flush.
  rm -f "${spool:?}"/*
  jq -cn '{project: "records", kind: "brief", task: "T1", text: "waiting"}' > "$spool/0000000160-a.json"
  cp "$spool/0000000160-a.json" "$spool/0000000161-b.json"
  touch -t 200001010000 "$spool/0000000160-a.json"
  flush() { (cd "$main" && source "$here/lib.sh" && source "$here/events.sh" && source "$here/event.sh" && hive_record_flush "$1"); }
  flush "http://127.0.0.1:$p500/records"
  check "files hived fails on are kept under their own names" "$(ls "$spool" | tr '\n' ' ')" "0000000160-a.json 0000000161-b.json "
  check "and keep their age" "$(find "$spool" -name '0000000160-a.json' -mtime +30 | wc -l | tr -d ' ')" 1
  flush "http://127.0.0.1:$down/records"
  check "a flush to a hived that is down loses nothing" "$(ls "$spool" | wc -l | tr -d ' ')" 2
  # Fails on the first, takes the second: the first doesn't hold the rest up.
  before="$(recs)"
  (
    cd "$main" || exit 1
    source "$here/lib.sh"; source "$here/events.sh"; source "$here/event.sh"
    real="$(declare -f hive_record_send)"
    eval "${real/hive_record_send/send_real}"
    hive_record_send() { case "$1" in *0000000160-a*) return 4 ;; *) send_real "$@" ;; esac; }
    hive_record_flush "$rec_url"
  )
  check "a flush goes past one hived fails on" "$(( $(recs) - before ))/$(ls "$spool" | tr '\n' ' ')" "1/0000000160-a.json "
  rm -f "${spool:?}"/*

  # A sender that is still going is left its file, however old the record is.
  jq -cn '{project: "records", kind: "brief", task: "T1", text: "in-flight"}' > "$spool/0000000170-c.json.sending-1-ff"
  before="$(recs)"
  flush "$rec_url"
  check "another sender's file is left to it" "$(( $(recs) - before ))/$(ls "$spool" | wc -l | tr -d ' ')" "0/1"
  # What was left behind counts towards the 200. Aged a day: over 10 minutes, under 30 days.
  for i in $(seq 100 219); do : > "$spool/0000000001-$i.json.sending-1-ff"; : > "$spool/.tmp-0000000002-$i"; done
  yesterday="$(date -d '-1 day' +%Y%m%d%H%M 2>/dev/null || date -v-1d +%Y%m%d%H%M)"
  touch -t "$yesterday" "${spool:?}"/.tmp-*
  printf 'over\n' | HIVE_PORT=$down bash "$here/event.sh" record brief T1 - >/dev/null
  check "leftovers count towards the limit" "$(find "$spool" -type f | wc -l | tr -d ' ')" 200
  rm -f "${spool:?}"/.tmp-* "${spool:?}"/*

  # A damaged file is refused by hived and dropped; a stale sending file is sent again.
  jq -cn '{project: "records", kind: "brief", task: "T1", text: "stale-body-7"}' > "$spool/0000000200-stale.json.sending-1-ff"
  touch -t 200001010000 "$spool/0000000200-stale.json.sending-1-ff"
  printf 'not json at all' > "$spool/0000000201-damaged.json"
  (cd "$main" && source "$here/lib.sh" && source "$here/events.sh" && source "$here/event.sh" && hive_record_flush "http://127.0.0.1:$port/records")
  check "a damaged file is dropped, not kept for ever" "$(ls "$spool" | wc -l | tr -d ' ')" 0
  check "a stale sending file is sent after all" "$(api "/api/projects/records/records?q=stale-body-7" | jq -r .total)" 1

  # Scratch: a project in the temp folder sends nothing without HIVE_PORT.
  before="$(recs)"
  say="$(printf 'scratch\n' | env -u HIVE_PORT HIVE_DEFAULT_PORT=$rec bash "$here/event.sh" record brief T1 -)"; rc=$?
  check "a scratch project without HIVE_PORT is not sent" "$rc/$(( $(recs) - before ))" "1/0"
  check "and says why" "$(grep -c 'sends nothing for a scratch project' <<<"$say")" 1
  say="$(printf 'bad port\n' | HIVE_PORT=abc bash "$here/event.sh" record brief T1 -)"; rc=$?
  check "a port that isn't a number is not sent" "$rc" 1

  # Text over a megabyte, in lines: the start goes, from a line start; the end and the cut line stay.
  line="$(printf 'z%.0s' $(seq 100))"
  { yes "$line" | head -n 12000; printf 'tail-marker-line\n'; } \
    | HIVE_PORT=$port bash "$here/event.sh" record check "" - >/dev/null 2>&1
  check "a check with no task is the claim's" "$(api "/api/projects/records/records?kind=check" | jq -r '.records[0].task')" "T1"
  big="$(api "/api/projects/records/records?q=tail-marker-line" | jq -r '.records[0].id')"
  got="$(api "/api/projects/records/records/$big" | jq -r '[.cut, (.bytes <= 1000200), (.text | startswith("[hive cut the start")), (.text | endswith("tail-marker-line\n"))] | join(" ")')"
  check "over a megabyte: cut, under a megabyte sent, the end kept" "$got" "true true true true"

  # Empty text: hived says so, and nothing is kept.
  say="$(printf '' | HIVE_PORT=$port bash "$here/event.sh" record check T1 -)"; rc=$?
  check "empty text is refused by hived" "$rc/$say" "1/hive: record not saved: there is no text"

  # Each body carries an id of its own, so one sent twice is one record.
  printf 'keyed one\n' | HIVE_PORT=$rec bash "$here/event.sh" record check T1 - >/dev/null
  printf 'keyed two\n' | HIVE_PORT=$rec bash "$here/event.sh" record check T1 - >/dev/null
  keys="$(for f in $(grep -l 'keyed ' "$recdir"/*.req); do tail -n +2 "$f" | jq -r .key | tr -d '\r'; done)"
  check "each body has its own key" "$(grep -c . <<<"$keys")/$(sort -u <<<"$keys" | grep -c .)" "2/2"
  stop_server
fi

# ---------- part: gate ----------

if [ "$part" = gate ]; then
  base="$work/g"; mkdir -p "$base" "$work/plain/scripts" "$work/plain/agents"
  # The gate without records: this checkout's own gate, with a hive_record that does nothing. The
  # gate's own record functions are emptied too: a fault in one would be on both sides, and hidden.
  cp "$here/lib.sh" "$here/events.sh" "$work/plain/scripts/"
  awk '/^allow\(\) \{/ { print "keep_record() { cat >/dev/null; return 0; }"; print "keep_stop_record() { return 0; }" } { print }' \
    "$here/gate.sh" > "$work/plain/scripts/gate.sh"
  check "the gate without records has its record functions emptied" \
    "$(grep -c '^keep_record() {' "$work/plain/scripts/gate.sh")/$(grep -c '^keep_stop_record() {' "$work/plain/scripts/gate.sh")" "2/2"
  echo 'hive_record() { cat >/dev/null; return 0; }' > "$work/plain/scripts/event.sh"
  cp "$here"/../agents/*.md "$work/plain/agents/"
  hived_mcp_main="$base/main"
  mkproj "$hived_mcp_main" "true"
  wt="$hived_mcp_main/.claude/worktrees/t1"
  (cd "$hived_mcp_main" && g worktree add -q "$wt" -b t1-wt)
  board "$hived_mcp_main"
  start_server

  # fixture <dir> <on_stop> <changed?>: a project with uncommitted work (unless "no").
  fixture() {
    mkproj "$1" "$2"
    [ "$3" = no ] || echo change > "$1/changed.txt"
  }
  # run <variant> <dir> <json> <port> <slot>: the gate as the app runs it, in <dir>. Its exit code
  # goes to $work/rc.<variant>, its output to out.<variant> and err.<variant>. The session is the
  # folder's name, so the two variants' runs never share a retry counter.
  run() {
    local script="$here/gate.sh" json
    [ "$1" = plain ] && script="$work/plain/scripts/gate.sh"
    json="$(printf '%s' "$3" | jq -c --arg s "$(basename "$2")" '.session_id = $s')"
    printf '%s' "$json" | (cd "$2" && env HIVE_PORT="$4" HIVE_GATE_SLOT="$5" bash "$script") > "$work/out.$1" 2> "$work/err.$1"
    echo $? > "$work/rc.$1"
  }
  stop_json() { jq -cn --arg s "$1" --arg e "${2:-Stop}" '{hook_event_name: $e, session_id: $s}'; }

  # compare <name> <on_stop> <changed> <json> <port> <slot> <wanted exit> [runs]: the gate
  # without records (plain) and with them (saving), side by side (each in its own fixture), must
  # agree on exit, stdout and stderr.
  compare() {
    local name="$1" on_stop="$2" changed="$3" json="$4" port_="$5" slot="$6" want="$7" runs="${8:-1}" k v
    for v in plain saving; do fixture "$base/$name-$v" "$on_stop" "$changed"; done
    pids=""
    for v in plain saving; do
      ( for k in $(seq "$runs"); do run "$v" "$base/$name-$v" "$json" "$port_" "$slot"; done ) &
      pids="$pids $!"
    done
    wait $pids
    rc_plain="$(cat "$work/rc.plain")"; rc_saving="$(cat "$work/rc.saving")"
    out_plain="$(cat "$work/out.plain")"; out_saving="$(cat "$work/out.saving")"
    err_plain="$(cat "$work/err.plain")"; err_saving="$(cat "$work/err.saving")"
    check "$name: exit, stdout and stderr match the gate without records" "$rc_plain|$out_plain|$err_plain" "$rc_saving|$out_saving|$err_saving"
    check "$name: exit $want" "$rc_saving" "$want"
  }

  fail_json="$(stop_json s-fail)"
  compare "pass" "true" yes "$(stop_json s-pass)" "$down" "$down" 0
  compare "fail" "echo BROKEN-CHECK; exit 3" yes "$fail_json" "$down" "$down" 2
  compare "exhausted" "echo BROKEN-CHECK; exit 3" yes "$(stop_json s-ex)" "$down" "$down" 0 2
  compare "fail with hived up" "echo BROKEN-CHECK; exit 3" yes "$(stop_json s-up)" "$port" "$port" 2
  compare "subagent implementer, failing" "echo BROKEN-CHECK; exit 3" yes "$(stop_json s-impl SubagentStop | jq -c '. + {agent_type: "hive:implementer", agent_id: "i1"}')" "$down" "$down" 2
  compare "subagent implementer, passing" "true" yes "$(stop_json s-impl2 SubagentStop | jq -c '. + {agent_type: "hive:implementer", agent_id: "i2"}')" "$down" "$down" 0
  compare "subagent reviewer" "echo BROKEN-CHECK; exit 3" yes "$(stop_json s-rev SubagentStop | jq -c --arg m "No findings." '. + {agent_type: "hive:reviewer", agent_id: "r1", last_assistant_message: $m}')" "$down" "$down" 0
  compare "background agents running" "echo BROKEN-CHECK; exit 3" yes "$(stop_json s-bg | jq -c '. + {background_tasks: [{type: "subagent"}]}')" "$down" "$down" 0
  mkdir -p "$base/paused-plain" "$base/paused-saving"
  for v in plain saving; do
    fixture "$base/paused-$v" "echo BROKEN-CHECK; exit 3" yes
    : > "$base/paused-$v/.git/hive-paused"
  done
  paused_pids=""
  for v in plain saving; do ( run "$v" "$base/paused-$v" "$(stop_json s-pause)" "$down" "$down" ) & paused_pids="$paused_pids $!"; done
  wait $paused_pids
  check "paused: exit, stdout and stderr match the gate without records" \
    "$(cat "$work/rc.plain")|$(cat "$work/out.plain")|$(cat "$work/err.plain")" \
    "$(cat "$work/rc.saving")|$(cat "$work/out.saving")|$(cat "$work/err.saving")"
  check "paused: passes and says so" "$(cat "$work/rc.saving")/$(grep -c paused "$work/err.saving")" "0/1"

  # A hung hived: saving makes the gate at most a few seconds slower than without records.
  # Both run at once, and each times itself.
  for v in plain saving; do fixture "$base/hang-$v" "echo BROKEN-CHECK; exit 3" yes; done
  hang_pids=""
  for v in plain saving; do
    ( began=$SECONDS; run "$v" "$base/hang-$v" "$fail_json" "$hang" "$hang"; echo $((SECONDS - began)) > "$work/t.$v" ) &
    hang_pids="$hang_pids $!"
  done
  wait $hang_pids
  t_plain="$(cat "$work/t.plain")"; t_saving="$(cat "$work/t.saving")"
  check "a hung hived adds at most 8 s ($t_plain s without records, $t_saving s with)" "$(( t_saving - t_plain <= 8 ))" 1

  # The failure is kept, as a check, and the spool keeps it while hived is down.
  spool="$base/fail-saving/.git/hive-hooks/records"
  check "a failed check is kept to send later when hived is down" "$(ls "$spool" 2>/dev/null | wc -l | tr -d ' ')" 1
  check "the gate without records keeps none" "$(ls "$base/fail-plain/.git/hive-hooks/records" 2>/dev/null | wc -l | tr -d ' ')" 0

  # A record that isn't made (a name hived won't take) leaves its text unread: the gate's errors
  # say nothing of it.
  fixture "$base/quiet" "true" yes
  printf '[project]\nname = "no such name!"\n\n[checks]\non_stop = "head -c 300000 /dev/zero | tr -c x x; exit 3"\n' > "$base/quiet/hive.toml"
  run saving "$base/quiet" "$(stop_json s-quiet)" "$down" "$down"
  check "a record not made adds nothing to the gate's errors" "$(cat "$work/rc.saving")/$(grep -ciE 'broken pipe|write error|hive: record' "$work/err.saving")" "2/0"

  # Reports and reviews with hived up: the rules of handover.md#task-records.
  cd "$wt" || exit 1
  before="$(count report)"
  hook() { printf '%s' "$1" | env HIVE_PORT=$port HIVE_GATE_SLOT=$port bash "$here/gate.sh" >/dev/null 2>&1; }
  says() { jq -cn --arg m "$1" --arg s "$2" '{hook_event_name: "Stop", session_id: $s, last_assistant_message: $m}'; }
  hook "$(says "T1 finished this. $long" s-rep1)"
  check "a report that starts with its task's id is kept" "$(count report)" "$((before + 1))"
  hook "$(says "Here is the summary. $long" s-rep2)"
  check "other talk is not a report" "$(count report)" "$((before + 1))"
  hook "$(says "T2 is built. $long" s-rep3)"
  check "another task's report is refused on this branch" "$(count report)" "$((before + 1))"
  hook "$(says "T1 used password=$secret in the run. $long" s-rep4)"
  check "a report's secret is removed before it is kept" "$(count report)" "$((before + 2))"
  latest="$(api "/api/projects/records/records?kind=report" | jq -r '.records[0].id')"
  check "and it is not in the text" "$(api "/api/projects/records/records/$latest" | jq -r '.text | contains("0123456789abcdefghij")')" false
  before="$(count review)"
  printf '%s' "$(jq -cn --arg m "Found one issue: token=$secret" '{hook_event_name: "SubagentStop", session_id: "s-rev2", agent_type: "hive:reviewer", agent_id: "r2", last_assistant_message: $m}')" \
    | env HIVE_PORT=$port HIVE_GATE_SLOT=$port bash "$here/gate.sh" >/dev/null 2>&1
  rid="$(api "/api/projects/records/records?kind=review" | jq -r '.records[0].id')"
  check "a reviewer's answer is kept, without its secret" "$(count review)/$(api "/api/projects/records/records/$rid" | jq -r '.text | contains("0123456789abcdefghij")')" "$((before + 1))/false"
  stop_server
fi

exit $fail
