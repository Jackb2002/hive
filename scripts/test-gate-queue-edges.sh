#!/usr/bin/env bash
# T20 edge cases for the stop gates' queue. Each scenario runs its own debug hived (own port and
# temp database) or a fake server, the scenarios at the same time. Nothing reaches the live hived
# or ~/.hive: each hived gets a temp HOME and HIVE_DB. Every process this starts is stopped by its
# exact id, and the temp folder is removed. Needs cargo (or HIVED_BIN, a debug build), jq, curl and
# Python 3; takes about a minute. Exit 1 when a check fails. docs/components/hooks.md#one-gate-at-a-time
here="$(cd "$(dirname "$0")" && pwd)"
. "$here/testlib.sh"; need_python
unset HIVE_PORT HIVE_DEFAULT_PORT HIVE_GATE_SLOT HIVE_GATE_WAIT CLAUDE_PROJECT_DIR

bin="${HIVED_BIN:-}"
if [ -z "$bin" ]; then
  bin="$(cd "$here/../hived" && cargo build --message-format=json 2>/dev/null \
    | jq -r 'select(.executable != null and .target.name == "hived") | .executable' | tr -d '\r' | tail -n 1)"
fi
[ -n "$bin" ] && [ -f "$bin" ] || { echo "FAIL: no debug hived (cargo build, or set HIVED_BIN)"; exit 1; }

root="$(mktemp -d)"
cleanup() {
  local f p
  for f in "$root"/*/pids; do
    [ -f "$f" ] || continue
    while read -r p; do [ -n "$p" ] && kill "$p" 2>/dev/null; done < "$f"
  done
  wait 2>/dev/null
  rm -rf "$root"
}
trap cleanup EXIT

ok()   { echo "PASS: $1"; }
bad()  { echo "FAIL: $1"; }
skip() { echo "SKIP: $1"; }

free_port() { "$PY" -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])' | tr -d '\r'; }
# scn <name>: this scenario's folder and a free port.
scn() { SCN_DIR="$root/$1"; mkdir -p "$SCN_DIR"; SCN_PORT="$(free_port)"; }
note_pid() { echo "$1" >> "$SCN_DIR/pids"; }

# start_hived <grace ms>: a debug hived on SCN_PORT, its own database and HOME; H_PID is set.
start_hived() {
  mkdir -p "$SCN_DIR/home" "$SCN_DIR/tmp"
  HIVE_DB="$SCN_DIR/home/hive.db" HIVE_PORT="$SCN_PORT" HOME="$SCN_DIR/home" HIVED_GATE_LEASE_MS=8000 \
    HIVED_GATE_GRACE_MS="$1" "$bin" >>"$SCN_DIR/hived.log" 2>&1 &
  H_PID=$!; note_pid "$H_PID"
  local i
  for i in $(seq 100); do
    curl -q -s -f --noproxy '*' "http://127.0.0.1:$SCN_PORT/api/build" >/dev/null 2>&1 && return 0
    sleep 0.2
  done
  bad "hived did not start on port $SCN_PORT: $(cat "$SCN_DIR/hived.log")"
  return 1
}
stop_hived() { kill "$H_PID" 2>/dev/null; wait "$H_PID" 2>/dev/null; }

# register <project name> <folder>: the project row the project route reads, name as given.
register() {
  "$PY" -c 'import sqlite3, sys
db = sqlite3.connect(sys.argv[1], timeout=10)
db.execute("INSERT INTO projects (name, root, config, updated_at) VALUES (?, ?, ?, ?)", (sys.argv[2], sys.argv[3], "", "2026-01-01T00:00:00Z"))
db.commit()' "$SCN_DIR/home/hive.db" "$1" "$2"
}

# mkproj <folder> <TOML value of name> [extra line]: a git repo with a hive.toml and an on_stop
# that logs "start TAG" / "end TAG" to $LOG and sleeps $SECS. FAIL_IT=1 makes it fail.
mkproj() {
  mkdir -p "$1" && (cd "$1" && git init -q) || return 1
  printf '[project]\nname = %s\n\n[checks]\non_stop = "bash run.sh"\n%s\n' "$2" "${3:-}" > "$1/hive.toml"
  cat > "$1/run.sh" <<'RUN'
echo "start $TAG" >> "$LOG"
sleep "${SECS:-3}"
echo "end $TAG" >> "$LOG"
[ -z "${FAIL_IT:-}" ] || { echo "the check's own error"; exit 1; }
RUN
  echo changed > "$1/changed.txt"
}

# inp <event> <session> [agent_type] [agent_id]: a hook's input, built by jq so quotes are escaped.
inp() {
  jq -cn --arg e "$1" --arg s "$2" --arg a "${3:-}" --arg g "${4:-}" \
    '{hook_event_name: $e, session_id: $s} + (if $a != "" then {agent_type: $a} else {} end) + (if $g != "" then {agent_id: $g} else {} end)'
}

# gate <tag> <folder> <input> [VAR=value...]: a gate in the background, its pid in gate_pid.
gate() {
  local tag="$1" proj="$2" input="$3"; shift 3
  printf '%s' "$input" > "$SCN_DIR/$tag.in"
  env HIVE_PORT="$SCN_PORT" HOME="$SCN_DIR/home" TMPDIR="$SCN_DIR/tmp" CLAUDE_PROJECT_DIR="$proj" \
    TAG="$tag" LOG="$SCN_DIR/runs.log" "$@" bash "$here/gate.sh" < "$SCN_DIR/$tag.in" \
    > "$SCN_DIR/$tag.out" 2> "$SCN_DIR/$tag.err" &
  gate_pid=$!; note_pid "$gate_pid"
}

until_true() {
  local end=$((SECONDS + $1)); shift
  while [ "$SECONDS" -lt "$end" ]; do "$@" >/dev/null 2>&1 && return 0; sleep 0.2; done
  return 1
}
logged() { grep -qx "$1" "$SCN_DIR/runs.log" 2>/dev/null; }
pos() { grep -nx "$1" "$SCN_DIR/runs.log" 2>/dev/null | head -n 1 | cut -d: -f1; }
max_at_once() { awk '/^start/ { n++; if (n > m) m = n } /^end/ { n-- } END { print m + 0 }' "$SCN_DIR/runs.log" 2>/dev/null; }
# queue_of <project name>: the gates the project route lists, as JSON.
queue_of() {
  curl -q -s -f --noproxy '*' "http://127.0.0.1:$SCN_PORT/api/projects/$(jq -rn --arg p "$1" '$p|@uri')" \
    | jq -c '.gates // []' 2>/dev/null | tr -d '\r'
}
queue_count() { queue_of "$1" | jq 'length' 2>/dev/null; }
# has_gates <project name> <n>: the route lists n gates (evaluated on each try by until_true).
has_gates() { [ "$(queue_count "$1")" = "$2" ]; }
# json_ok <file>: empty, or one valid JSON value (what a hook may print on stdout).
json_ok() { [ ! -s "$1" ] || jq -e . "$1" >/dev/null 2>&1; }

# ---- scenarios: each prints PASS/FAIL/SKIP lines to its own results file ----

scenario_subagent() {
  scn subagent || return
  start_hived 500 || return
  mkproj "$SCN_DIR/impl" '"impl"' && register impl "$SCN_DIR/impl"
  gate main "$SCN_DIR/impl" "$(inp Stop s-main)" SECS=15; m=$gate_pid
  until_true 20 logged "start main" || bad "the main session's gate never ran"
  gate impl "$SCN_DIR/impl" "$(inp SubagentStop s-main hive:implementer ag1)" SECS=1; i=$gate_pid
  gate rev "$SCN_DIR/impl" "$(inp SubagentStop s-main hive:reviewer ag2)" SECS=1; r=$gate_pid
  from=$SECONDS; wait "$r"; rr=$?; took=$((SECONDS - from))
  if [ "$rr" = 0 ] && ! logged "end main" && ! logged "start rev" && ! grep -q queued "$SCN_DIR/rev.err"; then
    ok "a reviewer's SubagentStop is not gated: no slot, no queue, no wait"
  else
    bad "reviewer SubagentStop: rc=$rr took=${took}s err=$(cat "$SCN_DIR/rev.err")"
  fi
  wait "$m"; rm=$?; wait "$i"; ri=$?
  [ "$rm$ri" = 00 ] && ok "the main gate and the implementer's gate both pass" || bad "exit codes $rm $ri: $(cat "$SCN_DIR/main.err" "$SCN_DIR/impl.err")"
  [ "$(max_at_once)" = 1 ] && ok "a Stop gate and an implementer SubagentStop gate share one slot" || bad "they overlapped: $(cat "$SCN_DIR/runs.log")"
  grep -q 'hive gate: gate queued, 1st in line' "$SCN_DIR/impl.err" && ok "the implementer waited in line behind the main session" || bad "impl.err: $(cat "$SCN_DIR/impl.err")"
  json_ok "$SCN_DIR/impl.out" && ok "the implementer's stdout is valid JSON or empty" || bad "impl stdout: $(cat "$SCN_DIR/impl.out")"
  stop_hived
}

scenario_mixed() {
  scn mixed || return
  start_hived 500 || return
  mkproj "$SCN_DIR/big" '"big"' 'max_parallel = "2"  # two at once' && register big "$SCN_DIR/big"
  mkproj "$SCN_DIR/small" '"small"' && register small "$SCN_DIR/small"
  gate b1 "$SCN_DIR/big" "$(inp Stop s-b1)" SECS=15; b1p=$gate_pid
  gate b2 "$SCN_DIR/big" "$(inp Stop s-b2)" SECS=15; b2p=$gate_pid
  until_true 20 logged "start b1" && until_true 20 logged "start b2" || bad "the two big gates never both started"
  gate s1 "$SCN_DIR/small" "$(inp Stop s-s1)" SECS=1; s1p=$gate_pid
  wait "$b1p"; r1=$?; wait "$b2p"; r2=$?; wait "$s1p"; r3=$?
  [ "$r1$r2$r3" = 000 ] && ok "all three gates pass across two projects with max_parallel 2 and unset" || bad "exit codes $r1 $r2 $r3"
  [ "$(max_at_once)" = 2 ] && ok "a project with max_parallel = \"2\" (and a comment) runs two at once" || bad "overlap was $(max_at_once): $(cat "$SCN_DIR/runs.log")"
  if [ "$(pos "start s1")" -gt "$(pos "end b1")" ] && [ "$(pos "start s1")" -gt "$(pos "end b2")" ]; then
    ok "the unset project (1 slot) waits until both 2-slot runs end"
  else
    bad "small ran beside the big gates: $(cat "$SCN_DIR/runs.log")"
  fi
  stop_hived
}

scenario_names() {
  scn names || return
  start_hived 500 || return
  mkproj "$SCN_DIR/pc" '"branchy"' && register branchy "$SCN_DIR/pc"
  mkproj "$SCN_DIR/pa" '"my proj ñ 🙂"' && register "my proj ñ 🙂" "$SCN_DIR/pa"
  (cd "$SCN_DIR/pc" && git symbolic-ref HEAD 'refs/heads/b"q"x')
  long="$("$PY" -c 'print("s" * 2000 + chr(34) + "\\n")' | tr -d '\r')"

  # ASCII quotes in a branch, and a 2000-character session id with quotes and a backslash.
  gate hc "$SCN_DIR/pc" "$(inp Stop "$long")" SECS=12; hcp=$gate_pid
  until_true 20 logged "start hc" || bad "holder hc never ran"
  gate gc "$SCN_DIR/pc" "$(inp Stop s-gc)" SECS=1; gcp=$gate_pid
  until_true 10 has_gates branchy 2
  branch="$(queue_of branchy | jq -r '.[] | select(.state == "running") | .branch' 2>/dev/null)"
  [ "$branch" = 'b"q"x' ] && ok "a gate on a branch with quotes is listed with its branch on the project route" || bad "route showed branch '$branch': $(queue_of branchy)"
  wait "$hcp"; rhc=$?; wait "$gcp"; rgc=$?
  [ "$rhc$rgc" = 00 ] && grep -q 'gate queued, 1st in line' "$SCN_DIR/gc.err" && ok "a 2000-character session id with quotes and a backslash queues normally" \
    || bad "quoted ids: rc $rhc $rgc err=$(cat "$SCN_DIR/gc.err")"
  json_ok "$SCN_DIR/gc.out" && json_ok "$SCN_DIR/hc.out" && ok "stdout stays valid JSON or empty with odd ids" || bad "stdout: $(cat "$SCN_DIR/gc.out")"

  # A project whose name has non-ASCII characters (the TOML is valid UTF-8).
  gate ha "$SCN_DIR/pa" "$(inp Stop s-ha)" SECS=12; hap=$gate_pid
  until_true 20 logged "start ha" || bad "holder ha never ran"
  gate ga "$SCN_DIR/pa" "$(inp Stop s-ga)" SECS=1; gap=$gate_pid
  if until_true 10 has_gates "my proj ñ 🙂" 2; then
    ok "a project named with non-ASCII characters is queued and listed under its name"
  else
    bad "non-ASCII project: $(cat "$SCN_DIR/ga.err"), listed gates: $(queue_of "my proj ñ 🙂")"
  fi
  wait "$hap"; wait "$gap"

  gate gx "$SCN_DIR/pc" "not json {" SECS=0; gxp=$gate_pid
  wait "$gxp"; rx=$?
  [ "$rx" = 0 ] && logged "end gx" && json_ok "$SCN_DIR/gx.out" && ok "a hook input that is not JSON still runs the checks" || bad "garbage input: rc=$rx err=$(cat "$SCN_DIR/gx.err")"
  stop_hived
}

scenario_term() {
  scn term || return
  start_hived 500 || return
  mkproj "$SCN_DIR/term" '"term"' && register term "$SCN_DIR/term"
  gate h "$SCN_DIR/term" "$(inp Stop s-h)" SECS=25; hp=$gate_pid
  until_true 20 logged "start h" || bad "holder never ran"
  gate q1 "$SCN_DIR/term" "$(inp Stop s-q1)" SECS=1; q1p=$gate_pid
  gate q2 "$SCN_DIR/term" "$(inp Stop s-q2)" SECS=1; q2p=$gate_pid
  until_true 10 has_gates term 3 || bad "the three gates never all showed: $(queue_of term)"
  from=$SECONDS; kill -TERM "$q1p"; wait "$q1p"; took=$((SECONDS - from))
  [ "$took" -le 10 ] && ok "a TERM-ed queued gate leaves at once (${took}s)" || bad "a TERM-ed queued gate took ${took}s to go"
  until_true 10 has_gates term 2 && ok "and is gone from the route" || bad "still listed: $(queue_of term)"
  from=$SECONDS; kill -TERM "$hp"
  until_true 30 logged "start q2"; took=$((SECONDS - from))
  if [ "$took" -le 10 ]; then
    ok "a TERM-ed running gate gives its slot back at once (next started ${took}s later)"
  else
    bad "the next gate started ${took}s after its holder was TERM-ed"
  fi
  wait "$hp"; rhp=$?; wait "$q2p"
  [ "$rhp" = 143 ] && ok "the TERM-ed holder exited 143" || bad "the holder exited $rhp, not 143 (was it the gate's own pid?)"
  stop_hived
}

scenario_pipe_retry() {
  scn pipe_retry || return
  start_hived 500 || return
  mkproj "$SCN_DIR/pipe" '"pipe"' && register pipe "$SCN_DIR/pipe"
  inp Stop s-pipe > "$SCN_DIR/pipe.in"
  from=$SECONDS
  timeout 90 env HIVE_PORT="$SCN_PORT" HOME="$SCN_DIR/home" TMPDIR="$SCN_DIR/tmp" CLAUDE_PROJECT_DIR="$SCN_DIR/pipe" \
    TAG=pipe LOG="$SCN_DIR/runs.log" SECS=2 bash "$here/gate.sh" < "$SCN_DIR/pipe.in" 2> "$SCN_DIR/pipe.err" \
    | cat > "$SCN_DIR/pipe.out"
  prc=${PIPESTATUS[0]}; took=$((SECONDS - from))
  [ "$prc" = 0 ] && [ "$took" -lt 30 ] && ok "a gate whose stdout is a pipe ends and closes it (${took}s)" || bad "through a pipe: rc=$prc after ${took}s"
  json_ok "$SCN_DIR/pipe.out" && ok "its stdout is valid JSON or empty" || bad "pipe stdout: $(cat "$SCN_DIR/pipe.out")"

  if [ -d /proc ]; then
    mark="mark$RANDOM$RANDOM"
    marked() { grep -l -a "HIVE_MARK=$mark" /proc/[0-9]*/environ 2>/dev/null | wc -l | tr -d ' '; }
    gate mk "$SCN_DIR/pipe" "$(inp Stop s-mk)" SECS=3 HIVE_MARK="$mark"; mkp=$gate_pid
    until_true 20 logged "start mk"
    during="$(marked)"
    wait "$mkp"
    after="$(marked)"
    if [ "$during" -ge 2 ] && [ "$after" = 0 ]; then
      ok "no process of a finished gate is left (it had $during while running)"
    else
      bad "$after process(es) left after the gate exited ($during while it ran)"
    fi
  else
    skip "no /proc here, so leftover processes of a gate are not looked for"
  fi

  mkproj "$SCN_DIR/retry" '"retry"' && register retry "$SCN_DIR/retry"
  mkproj "$SCN_DIR/other" '"other"' && register other "$SCN_DIR/other"
  gate hold "$SCN_DIR/retry" "$(inp Stop s-hold)" SECS=12; hp=$gate_pid
  until_true 20 logged "start hold" || bad "holder never ran"
  gate f1 "$SCN_DIR/retry" "$(inp Stop s-retry)" FAIL_IT=1 SECS=1; f1p=$gate_pid
  until_true 10 has_gates retry 2
  gate o "$SCN_DIR/other" "$(inp Stop s-other)" SECS=1; op=$gate_pid
  wait "$f1p"; f1rc=$?
  wait "$op"; orc=$?
  if [ "$f1rc" = 2 ] && head -n 1 "$SCN_DIR/f1.err" | grep -q '^hive gate failed (attempt 1 of 3)'; then
    ok "a queued gate whose checks fail exits 2 and leads with the failure"
  else
    bad "queued failure: rc=$f1rc err=$(cat "$SCN_DIR/f1.err")"
  fi
  if [ "$orc" = 0 ] && [ "$(pos "start o")" -gt "$(pos "end f1")" ]; then
    ok "the failed gate gave its slot back: the next gate ran straight after it"
  else
    bad "after the failure: rc=$orc log=$(cat "$SCN_DIR/runs.log")"
  fi
  wait "$hp"
  rcs=""
  for n in 2 3 4; do
    gate "f$n" "$SCN_DIR/retry" "$(inp Stop s-retry)" FAIL_IT=1 SECS=0; p=$gate_pid
    wait "$p"; rcs="$rcs $?"
  done
  [ "$rcs" = " 2 2 0" ] && ok "retries count through the queue: exit 2, 2, then 0 after max_stop_retries" || bad "exit codes:$rcs"
  grep -q '(attempt 2 of 3)' "$SCN_DIR/f2.err" && grep -q '(attempt 3 of 3)' "$SCN_DIR/f3.err" && grep -q 'still failing after 3 attempts' "$SCN_DIR/f4.err" \
    && ok "the retry messages count 2 of 3, 3 of 3, then give up" || bad "retry messages: $(cat "$SCN_DIR"/f[234].err)"
  json_ok "$SCN_DIR/f2.out" && json_ok "$SCN_DIR/f4.out" && ok "stdout of a failing gate is valid JSON or empty" || bad "failing stdout"
  stop_hived
}

# A fake hived for the server cases: mode junk (200 with junk), hang (never answers),
# hang-after-first (queued once, then silent), rubbish-since (grants with a since of "x").
write_fake() {
  cat > "$root/fake.py" <<'PY'
import http.server, socketserver, sys, time
port, mode, logf = int(sys.argv[1]), sys.argv[2], sys.argv[3]
count = [0]
REPLIES = {
    "junk": b"garbage, not json",
    "hang-after-first": b'{"granted":false,"position":1,"running":1,"since":5}',
    "rubbish-since": b'{"granted":true,"position":0,"running":1,"since":"x"}',
}
class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    def do_POST(self):
        size = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(size).decode("utf-8", "replace")
        with open(logf, "a", encoding="utf-8") as f:
            f.write(self.path + " " + body + "\n")
        count[0] += 1
        if mode == "hang" or (mode == "hang-after-first" and count[0] > 1):
            time.sleep(600)
            return
        out = REPLIES[mode]
        self.send_response(200)
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)
    def log_message(self, *args):
        pass
class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
Server(("127.0.0.1", port), Handler).serve_forever()
PY
}

scenario_fake() {
  local mode="$1" fake
  scn "fake-$mode" || return
  "$PY" -I "$root/fake.py" "$SCN_PORT" "$mode" "$SCN_DIR/requests.log" >/dev/null 2>&1 &
  fake=$!; note_pid "$fake"
  until_true 10 curl -q -s --noproxy '*' -o /dev/null "http://127.0.0.1:$SCN_PORT/" || { bad "$mode: fake server did not start"; return; }
  mkproj "$SCN_DIR/fk" '"fk"'
  from=$SECONDS
  gate g "$SCN_DIR/fk" "$(inp Stop s-fk)" SECS=3; gp=$gate_pid   # long enough for a heartbeat
  wait "$gp"; rc=$?; took=$((SECONDS - from))
  kill "$fake" 2>/dev/null; wait "$fake" 2>/dev/null
  case "$mode" in
    junk)
      [ "$rc" = 0 ] && logged "end g" && ! grep -q queued "$SCN_DIR/g.err" && json_ok "$SCN_DIR/g.out" \
        && ok "a hived answering 200 with junk: the checks run at once, with no slot" || bad "junk: rc=$rc took=${took}s err=$(cat "$SCN_DIR/g.err")" ;;
    hang)
      [ "$rc" = 0 ] && logged "end g" && [ "$took" -ge 10 ] && [ "$took" -lt 30 ] && grep -q 'without a slot: hived did not answer' "$SCN_DIR/g.err" \
        && grep -q gate/release "$SCN_DIR/requests.log" && json_ok "$SCN_DIR/g.out" \
        && ok "a hived that never answers: retried, then the checks run, saying so, and its place is given up (${took}s)" || bad "hang: rc=$rc took=${took}s" ;;
    hang-after-first)
      if [ "$rc" = 0 ] && logged "end g" && grep -q 'gate queued, 1st in line' "$SCN_DIR/g.err" \
          && grep -q 'hived stopped answering' "$SCN_DIR/g.err" && [ "$took" -ge 30 ] && json_ok "$SCN_DIR/g.out"; then
        ok "queued, then hived goes silent: after 30 s the checks run and it says so (${took}s)"
      else
        bad "hang-after-first: rc=$rc took=${took}s err=$(cat "$SCN_DIR/g.err")"
      fi ;;
    rubbish-since)
      [ "$rc" = 0 ] && logged "end g" && json_ok "$SCN_DIR/g.out" && ok "a grant with a since of \"x\": the checks run and stdout is clean" || bad "rubbish since: rc=$rc"
      if grep -q '"state":"running"' "$SCN_DIR/requests.log"; then
        ok "a grant with a since of \"x\" still sends its running heartbeat"
      else
        bad "no heartbeat after a grant with a since of \"x\": $(cat "$SCN_DIR/requests.log")"
      fi ;;
  esac
}

write_fake
for s in subagent mixed names term pipe_retry; do
  ( scenario_$s ) > "$root/$s.results" 2>&1 &
done
for m in junk hang hang-after-first rubbish-since; do
  ( scenario_fake "$m" ) > "$root/fake-$m.results" 2>&1 &
done
wait

for s in subagent mixed names term pipe_retry fake-junk fake-hang fake-hang-after-first fake-rubbish-since; do
  cat "$root/$s.results"
done
findings=$(cat "$root"/*.results 2>/dev/null | grep -c '^FAIL' || true)
[ "$findings" = 0 ] && echo "all checks passed" || echo "$findings check(s) failed"
[ "$findings" = 0 ]
