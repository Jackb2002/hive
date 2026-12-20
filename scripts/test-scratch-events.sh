#!/usr/bin/env bash
# Test: hooks keep scratch projects out of the live hived. Never touches port 7473: the default
# port is redirected to a dummy listener with HIVE_DEFAULT_PORT.
here="$(cd "$(dirname "$0")" && pwd)"
fail=0
ok()  { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; fail=1; }

work="$(mktemp -d)"
pids=()
trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null; wait "$p" 2>/dev/null; done; rm -rf "$work"' EXIT

# --- unit checks of hive_is_scratch
source "$here/events.sh"
mkdir -p "$work/scratchpad/x" "$work/plain"
home_dir="${HOME:-/nonexistent}/hive-test-not-scratch"
check() { # <expect scratch|real> <dir> <label>
  local got=real; hive_is_scratch "$2" && got=scratch
  [ "$got" = "$1" ] && ok "$3" || bad "$3 (got $got)"
}
check scratch "$work/plain" "temp dir is scratch"
check scratch "/private/tmp/claude-502/s/abc/scratchpad" "scratchpad path is scratch"
check scratch "/tmp" "/tmp is scratch"
check real "$home_dir" "home dir is not scratch"
check real "/tmpfoo/x" "/tmpfoo is not scratch (component boundary)"
check real "/Users/someone/scratchpads/x" "scratchpads (not scratchpad) is not scratch"

# --- listener: python server that records each request line to a file, answers 200
start_listener() { # <port-file> <log-file>
  python3 - "$1" "$2" <<'PY' &
import sys, http.server
pf, log = sys.argv[1], sys.argv[2]
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        n = int(self.headers.get('Content-Length', 0)); self.rfile.read(n)
        open(log, 'a').write(self.requestline + '\n')
        self.send_response(200); self.send_header('Content-Length', '0'); self.end_headers()
    def log_message(self, *a): pass
s = http.server.HTTPServer(('127.0.0.1', 0), H)
open(pf, 'w').write(str(s.server_address[1]))
s.serve_forever()
PY
  pids+=($!)
  for _ in $(seq 50); do [ -s "$1" ] && break; sleep 0.1; done
}

port_file="$work/port"; log="$work/requests.log"; : > "$log"
start_listener "$port_file" "$log"
port="$(cat "$port_file" 2>/dev/null)"
[ -n "$port" ] && [ "$port" != 7473 ] || { bad "dummy listener did not start"; exit 1; }

proj="$work/proj"; mkdir -p "$proj"
printf '[project]\nname = "scratch-test"\n' > "$proj/hive.toml"
start_json='{"hook_event_name":"SessionStart","session_id":"s1","source":"startup"}'

# 1. scratch project, HIVE_PORT unset: no request, event in the file
printf '%s' "$start_json" | env -u HIVE_PORT CLAUDE_PROJECT_DIR="$proj" HIVE_DEFAULT_PORT="$port" \
  bash "$here/lifecycle.sh"
[ ! -s "$log" ] && ok "scratch project without HIVE_PORT sends no request" || bad "request seen: $(cat "$log")"
grep -q '"kind":"session.start"' "$proj/.hive/events.jsonl" 2>/dev/null \
  && ok "scratch event written to .hive/events.jsonl" || bad "event missing from events.jsonl"

# 2. positive control: HIVE_PORT set explicitly, request arrives, nothing appended
rm -rf "$proj/.hive"
printf '%s' "$start_json" | env HIVE_PORT="$port" CLAUDE_PROJECT_DIR="$proj" \
  bash "$here/lifecycle.sh"
grep -q 'POST /events' "$log" && ok "explicit HIVE_PORT sends the request" || bad "no request with HIVE_PORT set"
[ ! -e "$proj/.hive/events.jsonl" ] && ok "accepted event not appended to file" || bad "event also appended"

exit $fail
