#!/usr/bin/env bash
# T20: stop gates take turns. Real gate.sh runs against debug hiveds this test starts on spare
# ports with temp databases (nothing reaches the live hived or ~/.hive). The scenarios don't
# depend on each other and run at the same time. Needs cargo (or HIVED_BIN, a debug build), jq,
# curl and Python 3; takes about a minute.
here="$(cd "$(dirname "$0")" && pwd)"
. "$here/testlib.sh"; need_python
ok()  { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; }

unset HIVE_PORT HIVE_DEFAULT_PORT HIVE_GATE_SLOT HIVE_GATE_WAIT CLAUDE_PROJECT_DIR

bin="${HIVED_BIN:-}"
if [ -z "$bin" ]; then
  bin="$(cd "$here/../hived" && cargo build --message-format=json 2>/dev/null \
    | jq -r 'select(.executable != null and .target.name == "hived") | .executable' | tr -d '\r' | tail -n 1)"
fi
[ -n "$bin" ] && [ -f "$bin" ] || { echo "FAIL: no debug hived (cargo build, or set HIVED_BIN)"; exit 1; }

root="$(mktemp -d)"
trap 'wait; rm -rf "$root"' EXIT
cleanup() {
  for p in $gates; do kill "$p" 2>/dev/null; done
  for f in "$work"/*.orphan; do [ -f "$f" ] && kill "$(cat "$f")" 2>/dev/null; done
  [ -n "$other_pid" ] && kill "$other_pid" 2>/dev/null
  [ -n "$hived_pid" ] && kill "$hived_pid" 2>/dev/null
  wait 2>/dev/null
}

free_port() { "$PY" -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])' | tr -d '\r'; }

# start_hived <grace ms>
start_hived() {
  HIVE_DB="$work/home/hive.db" HIVE_PORT="$port" HOME="$work/home" HIVED_GATE_LEASE_MS=8000 \
    HIVED_GATE_GRACE_MS="$1" "$bin" >>"$work/hived.log" 2>&1 &
  hived_pid=$!
  local i
  for i in $(seq 100); do
    curl -q -s -f --noproxy '*' "http://127.0.0.1:$port/api/build" >/dev/null 2>&1 && return 0
    sleep 0.2
  done
  echo "FAIL: hived did not start:"; cat "$work/hived.log"; exit 1
}
stop_hived() { kill "$hived_pid"; wait "$hived_pid" 2>/dev/null; hived_pid=""; }

# setup <scenario> [grace ms]: in the scenario's own subshell, its folder, port and projects q1
# and q2, and with a grace a hived that knows them.
setup() {
  work="$root/$1"; log="$work/runs.log"; port="$(free_port)"
  hived_pid=""; other_pid=""; gates=""
  trap cleanup EXIT
  mkdir -p "$work/tmp" "$work/home"
  reset_log
  # on_stop notes its start and end in one log, so two runs at once show as two starts in a row.
  for p in q1 q2; do
    mkdir -p "$work/$p"; git -C "$work/$p" init -q
    printf '[project]\nname = "%s"\n\n[checks]\non_stop = "bash run.sh"\n' "$p" > "$work/$p/hive.toml"
    cat > "$work/$p/run.sh" <<'RUN'
echo "start $TAG" >> "$LOG"
if [ -n "${ORPHAN:-}" ]; then echo $$ > "$ORPHAN"; exec sleep 60; fi
sleep "${SECS:-3}"
echo "end $TAG" >> "$LOG"
[ -z "${FAIL_IT:-}" ] || { echo "the check's own error"; exit 1; }
RUN
  done
  [ -n "${2:-}" ] || return 0
  start_hived "$2"
  # Registered as a session's MCP would, so the project route (where gates show) knows them.
  "$PY" -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1], timeout=10)
for p in ("q1", "q2"):
    db.execute("INSERT INTO projects (name, root, config, updated_at) VALUES (?, ?, ?, ?)", (p, sys.argv[2] + "/" + p, "", "2026-01-01T00:00:00Z"))
db.commit()' "$work/home/hive.db" "$work"
}

# gate <tag> <project> [VAR=value...]: a Stop gate in the background; its pid in $gate_pid.
gate() {
  local tag="$1" p="$2"; shift 2
  printf '{"hook_event_name":"Stop","session_id":"s-%s"}' "$tag" > "$work/$tag.in"
  env HIVE_PORT="$port" HOME="$work/home" TMPDIR="$work/tmp" CLAUDE_PROJECT_DIR="$work/$p" \
    TAG="$tag" LOG="$log" "$@" bash "$here/gate.sh" < "$work/$tag.in" > "$work/$tag.out" 2> "$work/$tag.err" &
  gate_pid=$!
  gates="$gates $gate_pid"
}
# until_true <seconds> <command...>
until_true() {
  local end=$((SECONDS + $1)); shift
  while [ "$SECONDS" -lt "$end" ]; do "$@" >/dev/null 2>&1 && return 0; sleep 0.2; done
  return 1
}
logged() { grep -qx "$1" "$log"; }
# max_at_once: the most on_stop runs going at the same time, from the log.
max_at_once() { awk '/^start/ { n++; if (n > m) m = n } /^end/ { n-- } END { print m + 0 }' "$log"; }
queue_of() { curl -q -s -f --noproxy '*' "http://127.0.0.1:$port/api/projects/$1" | jq -c '.gates // []' | tr -d '\r'; }
# in_line <project> <state>: the project's gates include one in that state.
in_line() { queue_of "$1" | grep -q "\"state\":\"$2\""; }
reset_log() { : > "$log"; }

scenario_turns() {
setup turns 500
# Three at once, one slot, two projects.
reset_log
gate a q1; a=$gate_pid
gate b q1; b=$gate_pid
gate c q2; c=$gate_pid
wait $a; ra=$?; wait $b; rb=$?; wait $c; rc=$?
[ "$ra$rb$rc" = 000 ] && ok "three gates at once all pass" || bad "exit codes $ra $rb $rc: $(cat "$work"/[abc].err)"
[ "$(grep -c '^end' "$log")" = 3 ] && ok "all three ran on_stop" || bad "log: $(cat "$log")"
[ "$(max_at_once)" = 1 ] && ok "they ran one after another" || bad "runs overlapped: $(cat "$log")"
grep -qh 'hive gate: gate queued, 2nd in line' "$work"/[abc].err && ok "a waiting gate says it is 2nd in line" || bad "no queued line: $(cat "$work"/[abc].err)"
grep -qh '"systemMessage":"hive gate: waited [0-9]*s in the gate queue; checks passed."' "$work"/[abc].out && ok "a gate that waited says so to the person" || bad "no systemMessage: $(cat "$work"/[abc].out)"
[ "$(queue_of q1)$(queue_of q2)" = "[][]" ] && ok "the queue is empty afterwards" || bad "left in the queue: $(queue_of q1) $(queue_of q2)"

# The same three with no queue to ask do overlap, so the check above can fail.
reset_log
gate na q1 HIVE_PORT= HIVE_DEFAULT_PORT=; a=$gate_pid
gate nb q1 HIVE_PORT= HIVE_DEFAULT_PORT=; b=$gate_pid
gate nc q2 HIVE_PORT= HIVE_DEFAULT_PORT=; c=$gate_pid
wait $a $b $c
[ "$(max_at_once)" -gt 1 ] && ok "without the queue the same three overlap" || bad "control did not overlap: $(cat "$log")"

}

scenario_failed() {
setup failed 500
# A gate that waited and failed: stderr starts with the failure.
reset_log
gate h q1 SECS=4; a=$gate_pid
until_true 20 logged "start h"
gate f q1 FAIL_IT=1 SECS=1; b=$gate_pid
wait $a; wait $b; rc=$?
[ "$rc" = 2 ] && head -n 1 "$work/f.err" | grep -q '^hive gate failed (attempt 1 of 3)' && ok "a failed gate that waited exits 2, leading with the failure" || bad "rc=$rc: $(cat "$work/f.err")"

}

scenario_paused() {
setup paused 500
# Paused: no slot taken, also while another gate holds it; pausing a queued gate ends its wait.
reset_log
gate hold q1 SECS=30; a=$gate_pid
until_true 20 logged "start hold"
: > "$work/q2/.git/hive-paused"
gate p q2; b=$gate_pid
wait $b; rc=$?
[ "$rc" = 0 ] && grep -q 'hive gate: paused' "$work/p.err" && ! grep -q queued "$work/p.err" && ! logged "end hold" && ok "a paused gate neither runs nor queues" || bad "paused: rc=$rc $(cat "$work/p.err")"
rm "$work/q2/.git/hive-paused"
gate pq q2; b=$gate_pid
until_true 20 in_line q2 waiting && ok "the queued gate shows on the project route" || bad "not shown: $(queue_of q2)"
: > "$work/q2/.git/hive-paused"
wait $b; rc=$?
[ "$rc" = 0 ] && grep -q 'hive gate: paused' "$work/pq.err" && ! logged "start pq" && ! logged "end hold" && ok "pausing while queued ends the wait without running" || bad "pause while queued: rc=$rc $(cat "$work/pq.err"; cat "$log")"
[ "$(queue_of q2)" = "[]" ] && ok "and leaves the queue" || bad "still queued: $(queue_of q2)"
rm "$work/q2/.git/hive-paused"

# The wait limit, and a gate run from inside another gate's checks.
gate lim q1 HIVE_GATE_WAIT=3 SECS=1; b=$gate_pid
wait $b; rc=$?
[ "$rc" = 0 ] && logged "end lim" && ! logged "end hold" && grep -q 'ran without a slot: still queued after 3s' "$work/lim.err" && grep -q 'ran without a slot' "$work/lim.out" && ok "past the wait limit it runs without a slot and says so" || bad "limit: rc=$rc $(cat "$work/lim.err"; cat "$log")"
gate in q1 HIVE_GATE_SLOT="$port" SECS=1; b=$gate_pid
wait $b
logged "end in" && ! logged "end hold" && ok "a gate inside a gate's checks does not queue behind it" || bad "nested: $(cat "$work/in.err"; cat "$log")"
wait $a

}

scenario_killed() {
setup killed 500
# A gate killed outright: its heartbeat sees it gone and gives the slot back.
reset_log
gate dead q1 ORPHAN="$work/dead.orphan"; a=$gate_pid
until_true 20 test -s "$work/dead.orphan"
gate next q2 SECS=1; b=$gate_pid
until_true 20 in_line q2 waiting
kill -9 $a; wait $a 2>/dev/null
from=$SECONDS
wait $b; rc=$?
took=$((SECONDS - from))
[ "$rc" = 0 ] && logged "end next" && [ "$took" -lt 20 ] && ok "a killed gate's slot is freed (after ${took}s)" || bad "killed gate: rc=$rc took=${took}s $(cat "$work/next.err"; cat "$log")"
! grep -q 'without a slot' "$work/next.err" && ok "the next gate got the slot itself" || bad "$(cat "$work/next.err")"
kill "$(cat "$work/dead.orphan")" 2>/dev/null; rm "$work/dead.orphan"
# With the heartbeat gone too (a whole process tree killed), the lease (8 s here) frees it.
printf '%s' '{"id":"ghost","project":"q1","state":"running"}' | curl -q -s -f --noproxy '*' --data-binary @- "http://127.0.0.1:$port/gate" >/dev/null
from=$SECONDS
gate after q2 SECS=0; wait $gate_pid; rc=$?; took=$((SECONDS - from))
[ "$rc" = 0 ] && [ "$took" -ge 5 ] && [ "$took" -lt 40 ] && ! grep -q 'without a slot' "$work/after.err" && ok "a slot nobody checks in for is freed by its lease (after ${took}s)" || bad "lease: rc=$rc took=${took}s $(cat "$work/after.err")"

}

scenario_handover() {
setup handover 500
# Hand-over: the hived goes, nothing holds the port for a moment, another takes it.
reset_log
gate run q1 SECS=20; a=$gate_pid
until_true 30 logged "start run"
gate wt q2 SECS=1; b=$gate_pid
until_true 20 in_line q2 waiting
stop_hived
sleep 3
start_hived 5000
until_true 8 in_line q1 running && ok "the running gate's next check-in gets its slot back" || bad "not re-adopted: $(queue_of q1)"
until_true 8 in_line q2 waiting && ok "the waiting gate rejoins by itself" || bad "not rejoined: $(queue_of q2)"
! logged "end run" || bad "the first run ended too early to prove anything"
wait $a; ra=$?; wait $b; rb=$?
[ "$ra$rb" = 00 ] && [ "$(max_at_once)" = 1 ] && [ "$(tr '\n' ' ' < "$log")" = "start run end run start wt end wt " ] && ok "across a hand-over the waiter runs only after the first finishes" || bad "hand-over: rc=$ra $rb $(cat "$log" "$work/wt.err")"
! grep -q 'without a slot' "$work/wt.err" && ok "the short gap did not make it give up" || bad "$(cat "$work/wt.err")"

}

scenario_gone() {
setup gone 500
# A hived that goes away for good while a gate is queued: it runs anyway, saying so.
reset_log
gate last q1 SECS=20; a=$gate_pid
until_true 20 logged "start last"
gate gone q2 SECS=1; b=$gate_pid
until_true 20 in_line q2 waiting
stop_hived
wait $b; rc=$?
[ "$rc" = 0 ] && logged "end gone" && grep -q 'hived stopped answering' "$work/gone.err" && ok "a queued gate runs if hived stays away" || bad "gone: rc=$rc $(cat "$work/gone.err")"
wait $a

}

scenario_absent() {
setup absent ""
# No hived at all, and one without the route: the checks run at once.
reset_log
from=$SECONDS
gate absent q1 SECS=0; wait $gate_pid; rc=$?
[ "$rc" = 0 ] && logged "end absent" && [ $((SECONDS - from)) -lt 8 ] && [ ! -s "$work/absent.err" ] && ok "with no hived the checks just run" || bad "absent: rc=$rc $((SECONDS - from))s $(cat "$work/absent.err")"
"$PY" -c '
import http.server, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.send_response(404); self.send_header("Content-Length", "0"); self.end_headers()
    def log_message(self, *a): pass
http.server.HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
' "$port" & other_pid=$!
until_true 10 curl -q -s --noproxy '*' -X POST "http://127.0.0.1:$port/gate"
gate old q1 SECS=0; wait $gate_pid; rc=$?
[ "$rc" = 0 ] && logged "end old" && [ ! -s "$work/old.err" ] && ok "with a hived without the route the checks just run" || bad "404: rc=$rc $(cat "$work/old.err")"
}

names="turns failed paused killed handover gone absent"
for n in $names; do [ "$n" = absent ] || ( "scenario_$n" ) > "$root/$n.results" 2>&1 & done
wait
# By itself: it times a gate, and the others slow the machine down.
( scenario_absent ) > "$root/absent.results" 2>&1
for n in $names; do cat "$root/$n.results"; done
# 24 checks: a scenario that died early counts as a failure too.
passed="$(cat "$root"/*.results | grep -c '^PASS')"
[ "$passed" = 24 ] || echo "FAIL: $passed of 24 checks passed"
[ "$passed" = 24 ] && ! cat "$root"/*.results | grep -q '^FAIL'
