#!/usr/bin/env bash
# Edge-case tests for T4 (scratch projects stay out of the live hived). Companion to
# test-scratch-events.sh. Never uses port 7473: every hook run sets HIVE_DEFAULT_PORT to a dummy
# recording listener, and any HIVE_PORT value used is a dummy, closed, or invalid port.
# Non-scratch project dirs are created under $HOME (removed on exit); scratch ones under mktemp.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"; need_python
unset KEEP_HIVE GATE_RC   # per-check switches for hook_check; never inherited
pass=0; fail=0; skipped=0
ok()  { pass=$((pass+1)); echo "PASS: $1"; }
bad() { fail=$((fail+1)); echo "FAIL: $1"; }
skip() { skipped=$((skipped+1)); echo "SKIP: $1"; }
RO=""; can_readonly && RO=1
LINKS=""; can_symlink && LINKS=1
NO_RO="(chmod doesn't stop writes here: Windows, or running as root)"
NO_LINKS="(this system can't make symlinks)"

work="$(mktemp -d)"
home_root="$(mktemp -d "$HOME/hive-t4-edge.XXXXXX")"
pids=()
cleanup() {
  for p in "${pids[@]}"; do kill "$p" 2>/dev/null; done
  chmod -R u+rwx "$work" "$home_root" 2>/dev/null
  rm -rf "$work" "$home_root"
  rm -f "${TMPDIR:-/tmp}"/hive-gate-t4edge-* 2>/dev/null
}
trap cleanup EXIT

# Preconditions: the scratch dirs must be scratch and the home dirs must not be.
[ -n "$HOME" ] && [ -d "$HOME" ] || { echo "FAIL: HOME unusable"; exit 1; }

# ---- dummy listeners --------------------------------------------------------
# listener.py <port-file> <log> <record|silent>: record answers POSTs with 200 and logs
# "<requestline> <content-length>"; silent accepts TCP connections and never answers.
cat > "$work/listener.py" <<'PY'
import sys, os, time, socketserver, http.server
pf, log, mode = sys.argv[1], sys.argv[2], sys.argv[3]
class Rec(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.0'
    def do_POST(self):
        n = int(self.headers.get('Content-Length', 0)); self.rfile.read(n)
        with open(log, 'a') as f: f.write('%s %d\n' % (self.requestline, n))
        self.send_response(200); self.send_header('Content-Length', '0'); self.end_headers()
    def log_message(self, *a): pass
class Silent(socketserver.BaseRequestHandler):
    def handle(self):
        with open(log, 'a') as f: f.write('CONNECT\n')
        time.sleep(30)
if mode == 'record':
    s = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Rec)
else:
    s = socketserver.ThreadingTCPServer(('127.0.0.1', 0), Silent)
    s.daemon_threads = True
open(pf + '.tmp', 'w').write(str(s.server_address[1])); os.replace(pf + '.tmp', pf)
s.serve_forever()
PY

# start_listener <name> <record|silent>: sets LPORT and LLOG.
start_listener() {
  local pf="$work/$1.port"
  LLOG="$work/$1.log"; : > "$LLOG"; rm -f "$pf"
  "$PY" "$work/listener.py" "$pf" "$LLOG" "$2" & pids+=($!)
  local i; for i in $(seq 100); do [ -s "$pf" ] && break; sleep 0.05; done
  LPORT="$(cat "$pf" 2>/dev/null)"
}
start_listener dummy record; DUMMY="$LPORT"; DUMMY_LOG="$LLOG"
start_listener silent silent; SILENT="$LPORT"
[ -n "$DUMMY" ] && [ "$DUMMY" != 7473 ] && [ -n "$SILENT" ] && [ "$SILENT" != 7473 ] \
  || { echo "FAIL: dummy listeners did not start"; exit 1; }
# A port with nothing listening (connection refused).
CLOSED="$("$PY" -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"

# ---- helpers ---------------------------------------------------------------
count_posts() { local n; n="$(grep -c 'POST /events' "$1" 2>/dev/null)"; echo "${n:-0}"; }

# run_hook <cwd> <script> <stdin-json> [VAR=value ...]: env is scrubbed of HIVE_PORT,
# HIVE_DEFAULT_PORT and CLAUDE_PROJECT_DIR; HIVE_DEFAULT_PORT is the dummy unless overridden.
run_hook() {
  local cwd="$1" script="$2" json="$3"; shift 3
  [ "$DUMMY" != 7473 ] || { echo "ABORT: dummy is 7473"; exit 3; }
  ( cd "$cwd" && printf '%s' "$json" | env -u HIVE_PORT -u HIVE_DEFAULT_PORT -u CLAUDE_PROJECT_DIR \
      HIVE_DEFAULT_PORT="$DUMMY" "$@" bash "$here/$script" ) >/dev/null 2>&1
}

# hook_check <label> <proj> <post yes|no> <file yes|no> <cwd> <script> <json> [VAR=value ...]
# proj is where .hive/events.jsonl is expected. Checks: exit 0, POST seen or not, file or not,
# and every file line is valid JSON.
hook_check() {
  local label="$1" proj="$2" wantpost="$3" wantfile="$4" cwd="$5" script="$6" json="$7"; shift 7
  local f="$proj/.hive/events.jsonl" n0 n1 rc gotpost gotfile probs=""
  [ -n "${KEEP_HIVE:-}" ] || rm -rf "$proj/.hive"   # KEEP_HIVE=1: the test set up .hive itself
  n0="$(count_posts "$DUMMY_LOG")"
  run_hook "$cwd" "$script" "$json" "$@"; rc=$?
  n1="$(count_posts "$DUMMY_LOG")"
  if [ "$n1" -gt "$n0" ]; then gotpost=yes; else gotpost=no; fi
  if [ -f "$f" ] && [ -s "$f" ]; then gotfile=yes; else gotfile=no; fi
  [ "$rc" = "${GATE_RC:-0}" ] || probs="$probs exit=$rc"
  [ "$gotpost" = "$wantpost" ] || probs="$probs post=$gotpost(want $wantpost)"
  [ "$gotfile" = "$wantfile" ] || probs="$probs file=$gotfile(want $wantfile)"
  if [ "$gotfile" = yes ] && ! jq -c . < "$f" >/dev/null 2>&1; then probs="$probs bad-json-in-file"; fi
  if [ -z "$probs" ]; then ok "$label"; else bad "$label:$probs"; fi
}

# scratch_says <TMPDIR value or -> <dir>: prints scratch or real via hive_is_scratch.
scratch_says() (
  if [ "$1" = - ]; then unset TMPDIR; else TMPDIR="$1"; export TMPDIR; fi
  source "$here/events.sh"
  if hive_is_scratch "$2"; then echo scratch; else echo real; fi
)
check_scratch() { # <expect scratch|real> <TMPDIR or -> <dir> <label>
  local got; got="$(scratch_says "$2" "$3")"
  [ "$got" = "$1" ] && ok "$4" || bad "$4 (got $got, want $1)"
}

mk_proj() { # <root> <name>: a dir with a hive.toml naming a project; prints the path
  mkdir -p "$1/$2" && printf '[project]\nname = "t4-edge"\n' > "$1/$2/hive.toml" && printf '%s\n' "$1/$2"
}

START='{"hook_event_name":"SessionStart","session_id":"s1","source":"startup"}'

# ==== A. hive_is_scratch: path and TMPDIR edge cases =========================
mkdir -p "$work/td/sub" "$home_root/tdir/p" "$home_root/real-tmp/p" "$home_root/a/b" \
         "$work/x" "$work/sp ace/it's \$HOME;x" "$home_root/g[1]*?" "$home_root/scratchpad" \
         "$home_root/my-scratchpad/p" "$home_root/scratchpads/p" "$home_root/scratchpad-x/p"
if [ -n "$LINKS" ]; then
  ln -s "$home_root/real-tmp" "$home_root/tlink"
  ln -s "$work/td/sub" "$home_root/link-to-scratch"
  ln -s "$home_root/a/b" "$work/link-to-home"
fi

check_scratch scratch "$work/td/" "$work/td/sub" "A1 TMPDIR with trailing slash, dir under it"
check_scratch scratch "$home_root/tdir" "$home_root/tdir/p" "A2 TMPDIR (custom, no trailing slash)"
check_scratch scratch "$home_root/tdir/" "$home_root/tdir/p/" "A3 TMPDIR trailing slash and dir trailing slash"
check_scratch real - "$home_root/tdir/p" "A4 TMPDIR unset, custom tmp dir is not scratch"
check_scratch real "/" "$home_root/tdir/p" "A5 TMPDIR=/ does not make everything scratch"
check_scratch scratch "$home_root" "$home_root/tdir/p" "A6 TMPDIR pointing at a real folder makes it scratch (observed, see report)"
check_scratch real "$home_root/nope" "$home_root/tdir/p" "A7 TMPDIR nonexistent, dir not under temp is real"
if [ -n "$LINKS" ]; then
check_scratch scratch "$home_root/tlink/" "$home_root/real-tmp/p" "A8 TMPDIR is a symlink, dir is its target"
check_scratch scratch - "$home_root/link-to-scratch" "A9 symlink under home resolving into temp is scratch"
check_scratch real - "$work/link-to-home" "A10 symlink under temp resolving to home is real (physical path)"
else skip "A8-A10 scratch detection through symlinks $NO_LINKS"; fi
check_scratch scratch - "$work/sp ace/it's \$HOME;x" "A11 spaces, quote, dollar, semicolon in scratch path"
check_scratch real - "$home_root/g[1]*?" "A12 glob characters in a real path are literal"
check_scratch scratch - "$home_root/scratchpad" "A13 a dir named exactly scratchpad is scratch"
check_scratch scratch - "$home_root/my-scratchpad/p/../../scratchpad" "A14 .. traversal into scratchpad"
check_scratch real - "$home_root/scratchpads/p" "A15 scratchpads (plural) is not scratch"
check_scratch real - "$home_root/scratchpad-x/p" "A16 scratchpad-x is not scratch"
check_scratch real - "$home_root/my-scratchpad/p" "A17 my-scratchpad is not scratch"
check_scratch scratch - "$work/x/../$(basename "$work")" "A18 .. resolving back into TMPDIR is scratch"
check_scratch scratch - "/tmp" "A19 /tmp itself is scratch"
check_scratch scratch - "/private/var/folders/zz/T/nonexistent-dir" "A20 nonexistent /private/var/folders path is scratch"
check_scratch scratch - "/var/tmp/nonexistent-dir" "A21 nonexistent /var/tmp path is scratch"
check_scratch real - "/tmpfoo/nonexistent" "A22 /tmpfoo nonexistent is not scratch"
check_scratch real - "$HOME" "A23 HOME itself is not scratch"

# ==== B. hook entry points (lifecycle.sh) ====================================
S="$(mk_proj "$work" proj-b1)"      # scratch project (under TMPDIR)
SP="$(mk_proj "$work" "proj b 'q' \$x;y
nl")"                              # scratch, spaces, quotes, dollar, newline
R="$(mk_proj "$home_root" proj-b2)" # real project (under HOME)
RSP="$(mk_proj "$home_root" "real proj  x")"

hook_check "B1 scratch, HIVE_PORT unset: no POST, event in file" "$S" no yes "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S"
hook_check "B2 scratch, HIVE_PORT empty string: treated as unset" "$S" no yes "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S" HIVE_PORT=
hook_check "B3 scratch, HIVE_PORT=dummy explicit: POST, no file" "$S" yes no "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S" HIVE_PORT="$DUMMY"
hook_check "B4 scratch, HIVE_PORT=abc (invalid): no POST, file" "$S" no yes "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S" HIVE_PORT=abc
hook_check "B5 scratch, HIVE_PORT=' <dummy>' (leading space): no POST, file" "$S" no yes "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S" HIVE_PORT=" $DUMMY"
hook_check "B6 scratch, HIVE_PORT=closed port: no POST, file, exit 0" "$S" no yes "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S" HIVE_PORT="$CLOSED"
hook_check "B7 scratch, CLAUDE_PROJECT_DIR unset (uses cwd): no POST, file in cwd" "$S" no yes "$S" lifecycle.sh "$START"
hook_check "B8 scratch with spaces/quotes/newline in name: no POST, file" "$SP" no yes "$SP" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$SP"
hook_check "B9 CLAUDE_PROJECT_DIR scratch but cwd is real: no POST" "$S" no yes "$R" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S"
hook_check "B10 CLAUDE_PROJECT_DIR real but cwd is scratch: POST, no file in cwd" "$R" yes no "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R"
hook_check "B11 real project, HIVE_PORT unset: POST to dummy, no file" "$R" yes no "$R" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R"
hook_check "B12 real project with spaces, cwd only: POST" "$RSP" yes no "$RSP" lifecycle.sh "$START"
hook_check "B13 real project, HIVE_PORT empty: POST to dummy" "$R" yes no "$R" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R" HIVE_PORT=
hook_check "B14 real project, HIVE_DEFAULT_PORT empty: no POST, file (never 7473)" "$R" no yes "$R" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R" HIVE_DEFAULT_PORT=
hook_check "B15 real project, HIVE_DEFAULT_PORT=abc: no POST, file" "$R" no yes "$R" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R" HIVE_DEFAULT_PORT=abc
hook_check "B16 real project, default port refused: no POST, file" "$R" no yes "$R" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R" HIVE_DEFAULT_PORT="$CLOSED"
hook_check "B17 scratch, HIVE_PORT=closed: file only" "$S" no yes "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S" HIVE_PORT="$CLOSED"

# Timing: a listener that accepts and never answers must not hold the hook past its 1 s cap.
t0="$(date +%s)"
hook_check "B18 real project, silent listener: file written (POST times out)" "$R" no yes "$R" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R" HIVE_DEFAULT_PORT="$SILENT"
dt=$(( $(date +%s) - t0 ))
[ "$dt" -le 4 ] && ok "B19 silent listener does not stall the hook (${dt}s for B18)" || bad "B19 hook took ${dt}s with silent listener"
t0="$(date +%s)"
hook_check "B20 scratch, HIVE_PORT=silent listener: file written, bounded time" "$S" no yes "$S" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$S" HIVE_PORT="$SILENT"
dt=$(( $(date +%s) - t0 ))
[ "$dt" -le 4 ] && ok "B21 scratch + silent explicit port returns in ${dt}s" || bad "B21 took ${dt}s"

# ==== C. bad input and odd hook data =========================================
hook_check "C1 scratch, stdin not JSON: no event, exit 0" "$S" no no "$S" lifecycle.sh "not json" CLAUDE_PROJECT_DIR="$S"
hook_check "C2 scratch, empty stdin: no event, exit 0" "$S" no no "$S" lifecycle.sh "" CLAUDE_PROJECT_DIR="$S"
hook_check "C3 scratch, JSON array stdin: no event, exit 0" "$S" no no "$S" lifecycle.sh "[1,2]" CLAUDE_PROJECT_DIR="$S"
hook_check "C4 scratch, unknown hook_event_name: no event" "$S" no no "$S" lifecycle.sh '{"hook_event_name":"Nope"}' CLAUDE_PROJECT_DIR="$S"
hook_check "C5 scratch, numeric session_id: event still written" "$S" no yes "$S" lifecycle.sh '{"hook_event_name":"SessionStart","session_id":42}' CLAUDE_PROJECT_DIR="$S"
NOTOML="$work/proj-notoml"; mkdir -p "$NOTOML"
hook_check "C6 scratch, no hive.toml: nothing written, no POST" "$NOTOML" no no "$NOTOML" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$NOTOML"
NONAME="$work/proj-noname"; mkdir -p "$NONAME"; printf '[other]\nname = "x"\n' > "$NONAME/hive.toml"
hook_check "C7 scratch, hive.toml without [project] name: nothing written" "$NONAME" no no "$NONAME" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$NONAME"

BIG="$("$PY" -c 'print("x" * 1048576)')"
BIGSTART='{"hook_event_name":"SessionStart","session_id":"'"$BIG"'","source":"startup"}'
hook_check "C8 scratch, 1 MB session_id: event in file, valid JSON" "$S" no yes "$S" lifecycle.sh "$BIGSTART" CLAUDE_PROJECT_DIR="$S"
# Non-scratch: either the POST arrives or the event lands in the file; it must not be lost.
hook_check_big() {
  local n0 n1 f="$R/.hive/events.jsonl"
  rm -rf "$R/.hive"; n0="$(count_posts "$DUMMY_LOG")"
  run_hook "$R" lifecycle.sh "$BIGSTART" CLAUDE_PROJECT_DIR="$R"; local rc=$?
  n1="$(count_posts "$DUMMY_LOG")"
  if [ "$n1" -gt "$n0" ] || [ -s "$f" ]; then ok "C9 real, 1 MB session_id: delivered (post=$([ "$n1" -gt "$n0" ] && echo yes || echo no), file=$([ -s "$f" ] && echo yes || echo no)), exit $rc"
  else bad "C9 real, 1 MB session_id: event lost (exit $rc)"; fi
}
hook_check_big

# ==== D. OS errors ===========================================================
D1="$(mk_proj "$work" proj-d1)"; printf 'keep\n' > "$D1/.hive"
KEEP_HIVE=1 hook_check "D1 scratch, .hive is a regular file: exit 0, file untouched" "$D1" no no "$D1" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$D1"
[ "$(cat "$D1/.hive" 2>/dev/null)" = keep ] && ok "D1b .hive file content unchanged" || bad "D1b .hive file was modified"

if [ -n "$RO" ]; then
D2="$(mk_proj "$work" proj-d2)"; mkdir "$D2/.hive"; chmod 555 "$D2/.hive"
KEEP_HIVE=1 hook_check "D2 scratch, .hive read-only: exit 0, nothing written" "$D2" no no "$D2" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$D2"
chmod 755 "$D2/.hive"
else skip "D2 read-only .hive $NO_RO"; fi

D3="$(mk_proj "$work" proj-d3)"; mkdir -p "$D3/.hive/events.jsonl"
KEEP_HIVE=1 hook_check "D3 scratch, events.jsonl is a directory: exit 0" "$D3" no no "$D3" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$D3"

# /dev/full exists only on Linux; on macOS the link dangles and this checks a failed open instead.
# test-hooks-hostile.sh (H7, H8, G4) covers a real full disk on any system.
if [ -n "$LINKS" ]; then
D4="$(mk_proj "$work" proj-d4)"; mkdir -p "$D4/.hive"; ln -s /dev/full "$D4/.hive/events.jsonl"
KEEP_HIVE=1 hook_check "D4 scratch, events.jsonl -> /dev/full (ENOSPC): exit 0" "$D4" no no "$D4" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$D4"
else skip "D4 events.jsonl -> /dev/full $NO_LINKS"; fi

if [ -n "$RO" ]; then
D5="$(mk_proj "$work" proj-d5)"; chmod 555 "$D5"
hook_check "D5 scratch, project dir read-only: exit 0, no .hive created" "$D5" no no "$D5" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$D5"
chmod 755 "$D5"
else skip "D5 read-only project dir $NO_RO"; fi

# ==== E. concurrency =========================================================
E="$(mk_proj "$work" proj-e)"; rm -rf "$E/.hive"
workers=()
for i in $(seq 30); do run_hook "$E" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$E" & workers+=($!); done
for p in "${workers[@]}"; do wait "$p"; done
lines="$(wc -l < "$E/.hive/events.jsonl" 2>/dev/null | tr -d ' ')"
if [ "$lines" = 30 ] && jq -c . "$E/.hive/events.jsonl" >/dev/null 2>&1; then ok "E1 30 concurrent scratch events: 30 intact JSON lines"
else bad "E1 concurrent scratch events: lines=$lines (want 30) or interleaved JSON"; fi

R2="$(mk_proj "$home_root" proj-e2)"; rm -rf "$R2/.hive"
n0="$(count_posts "$DUMMY_LOG")"; workers=()
for i in $(seq 30); do run_hook "$R2" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$R2" & workers+=($!); done
for p in "${workers[@]}"; do wait "$p"; done
n1="$(count_posts "$DUMMY_LOG")"
if [ $((n1 - n0)) = 30 ] && [ ! -e "$R2/.hive/events.jsonl" ]; then ok "E2 30 concurrent real events: 30 POSTs, no file"
else bad "E2 concurrent real events: posts=$((n1 - n0)) (want 30), file exists=$([ -e "$R2/.hive/events.jsonl" ] && echo yes || echo no)"; fi

E3="$(mk_proj "$work" proj-e3)"; E4="$(mk_proj "$home_root" proj-e4)"; rm -rf "$E3/.hive" "$E4/.hive"
n0="$(count_posts "$DUMMY_LOG")"; workers=()
for i in $(seq 10); do
  run_hook "$E3" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$E3" & workers+=($!)
  run_hook "$E4" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$E4" & workers+=($!)
done
for p in "${workers[@]}"; do wait "$p"; done
n1="$(count_posts "$DUMMY_LOG")"; sc="$(wc -l < "$E3/.hive/events.jsonl" 2>/dev/null | tr -d ' ')"
if [ $((n1 - n0)) = 10 ] && [ "$sc" = 10 ] && [ ! -e "$E4/.hive/events.jsonl" ]; then ok "E3 mixed 10 scratch + 10 real in parallel: routed correctly"
else bad "E3 mixed parallel: posts=$((n1 - n0)) (want 10), scratch lines=$sc (want 10)"; fi

# ==== F. other entry points: gate.sh, event.sh ==============================
G="$work/proj-gate"; mkdir -p "$G"; printf '[project]\nname = "t4-gate"\non_stop = "false"\nmax_stop_retries = 3\n' > "$G/hive.toml"
( cd "$G" && git init -q && echo dirty > f.txt )
GSID="t4edge-$$"
STOP='{"hook_event_name":"Stop","session_id":"'"$GSID"'"}'
# A failing gate blocks the stop with exit 2 (that is its job), so exit 2 is expected here, not 0.
GATE_RC=2 hook_check "F1 scratch git project, failing on_stop: event in file, no POST" "$G" no yes "$G" gate.sh "$STOP" CLAUDE_PROJECT_DIR="$G"
grep -q '"kind":"gate.run"' "$G/.hive/events.jsonl" 2>/dev/null && ok "F1b gate.run recorded in file" || bad "F1b gate.run missing"
rm -f "${TMPDIR:-/tmp}/hive-gate-$GSID"

SUB='{"hook_event_name":"SubagentStop","session_id":"'"$GSID"'","agent_type":"reviewer","agent_id":"a1"}'
hook_check "F2 scratch, SubagentStop (reviewer): agent.stop in file, no POST" "$G" no yes "$G" gate.sh "$SUB" CLAUDE_PROJECT_DIR="$G"

GR="$(mk_proj "$home_root" proj-gate-real)"; ( cd "$GR" && git init -q && echo dirty > f.txt ); printf 'on_stop = "false"\nmax_stop_retries = 3\n' >> "$GR/hive.toml"
# Same as F1: the failing gate exits 2 to block the stop.
GATE_RC=2 hook_check "F3 real git project, failing on_stop: POST to dummy, no file" "$GR" yes no "$GR" gate.sh "$STOP" CLAUDE_PROJECT_DIR="$GR"
rm -f "${TMPDIR:-/tmp}/hive-gate-$GSID"

EV="$work/proj-event"; mkdir -p "$EV"; printf '[project]\nname = "t4-ev"\n' > "$EV/hive.toml"
( cd "$EV" && env -u HIVE_PORT -u CLAUDE_PROJECT_DIR HIVE_DEFAULT_PORT="$DUMMY" bash "$here/event.sh" task.stage '{"from":"a","to":"b"}' T9 ) >/dev/null 2>&1
if [ "$(count_posts "$DUMMY_LOG")" -ge 0 ] && grep -q '"task":"T9"' "$EV/.hive/events.jsonl" 2>/dev/null && grep -q '"kind":"task.stage"' "$EV/.hive/events.jsonl"; then
  ok "F4 event.sh from scratch cwd: written to file with task T9"
else bad "F4 event.sh from scratch cwd: file missing or wrong"; fi
rm -rf "$EV/.hive"
F4POST0="$(count_posts "$DUMMY_LOG")"
( cd "$EV" && env -u HIVE_PORT -u CLAUDE_PROJECT_DIR HIVE_DEFAULT_PORT="$DUMMY" bash "$here/event.sh" task.stage '{"from":"a"}' ) >/dev/null 2>&1
[ "$(count_posts "$DUMMY_LOG")" = "$F4POST0" ] && ok "F4b event.sh no-task from scratch cwd: no POST" || bad "F4b event.sh from scratch sent a POST"
( cd "$EV" && env -u HIVE_PORT -u CLAUDE_PROJECT_DIR bash "$here/event.sh" ) >/dev/null 2>&1; rc=$?
[ "$rc" = 0 ] && ok "F5 event.sh with no args: usage, exit 0" || bad "F5 event.sh no args exit $rc"

# ==== G. post-edit.sh must never send events =================================
PE="$(mk_proj "$home_root" proj-pe)"; printf 'on_edit = "true"\n' >> "$PE/hive.toml"
PE0="$(count_posts "$DUMMY_LOG")"
( cd "$PE" && printf '{}' | env -u HIVE_PORT -u CLAUDE_PROJECT_DIR HIVE_DEFAULT_PORT="$DUMMY" CLAUDE_PROJECT_DIR="$PE" bash "$here/post-edit.sh" ) >/dev/null 2>&1
[ "$(count_posts "$DUMMY_LOG")" = "$PE0" ] && ok "G1 post-edit.sh sends no events" || bad "G1 post-edit.sh posted an event"

echo "---"
echo "passed: $pass  failed: $fail  skipped: $skipped"
[ "$fail" = 0 ]
