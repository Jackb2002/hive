#!/usr/bin/env bash
# T30: events carry the project's whole name, accents included, and a name hived can't read
# whole (a quote in it) is refused, not cut short. A dummy listener stands in for hived; like it,
# the listener takes only UTF-8 JSON. Never touches port 7473. Needs git, jq, curl and Python 3.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"; need_python
fail=0
ok()  { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; fail=1; }

unset HIVE_PORT HIVE_DEFAULT_PORT HIVE_GATE_SLOT HIVE_GATE_WAIT CLAUDE_PROJECT_DIR

work="$(mktemp -d)"
pid=""
trap '[ -n "$pid" ] && kill "$pid" 2>/dev/null; wait 2>/dev/null; rm -rf "$work"' EXIT

# The listener appends "<path> <body>" to the log for each body it accepts, answering 202 (and
# granting a gate its slot); a body that is not UTF-8 JSON gets 400.
log="$work/requests.log"; : > "$log"
"$PY" - "$work/port" "$log" <<'PY' &
import sys, json, http.server
pf, log = sys.argv[1], sys.argv[2]
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        try:
            json.loads(body.decode('utf-8'))
            open(log, 'ab').write(self.path.encode() + b' ' + body.strip() + b'\n')
            code, out = 202, b'{"granted":true,"position":0,"since":1}'
        except ValueError:
            code, out = 400, b'{}'
        self.send_response(code); self.send_header('Content-Length', str(len(out))); self.end_headers()
        self.wfile.write(out)
    def log_message(self, *a): pass
s = http.server.HTTPServer(('127.0.0.1', 0), H)
open(pf, 'w').write(str(s.server_address[1]))
s.serve_forever()
PY
pid=$!
for _ in $(seq 50); do [ -s "$work/port" ] && break; sleep 0.1; done
port="$(cat "$work/port" 2>/dev/null)"
[ -n "$port" ] && [ "$port" != 7473 ] || { bad "dummy listener did not start"; exit 1; }

proj="$work/proj"; mkdir -p "$proj"
file="$proj/.hive/events.jsonl"
# toml <text>: the project's hive.toml, with %b escapes; the log and event file start empty.
toml() { printf '%b' "$1" > "$proj/hive.toml"; rm -rf "$proj/.hive"; : > "$log"; }
# send [port]: one event through event.sh; no port means hived is off. stderr in $work/err.
send() {
  if [ -n "${1:-}" ]; then HIVE_PORT="$1" CLAUDE_PROJECT_DIR="$proj" bash "$here/event.sh" review.finding 2>"$work/err"
  else HIVE_DEFAULT_PORT="" CLAUDE_PROJECT_DIR="$proj" bash "$here/event.sh" review.finding 2>"$work/err"; fi
}
# field <file> <jq-filter>: from the file's first line, after the path if there is one.
field() { sed -n '1s/^[^{]*//p' "$1" 2>/dev/null | jq -r "$2" 2>/dev/null | tr -d '\r'; }

name=$'Caf\xc3\xa9 \xc5\x81\xc3\xb3d\xc5\xba \xe6\x97\xa5\xe6\x9c\xac'   # Café Łódź 日本
branch=$'caf\xc3\xa9-\xc3\xbc'
git -C "$proj" init -q && git -C "$proj" symbolic-ref HEAD "refs/heads/$branch"

# 1. Accents reach the listener, project and branch both, and nothing falls back to the file.
toml "[project]\nname = \"$name\"\n"
send "$port"
[ "$(field "$log" .project)" = "$name" ] && ok "non-ASCII name arrives whole" || bad "sent: $(cat "$log")"
[ "$(field "$log" .branch)" = "$branch" ] && ok "non-ASCII branch arrives whole" || bad "branch: $(cat "$log")"
[ ! -e "$file" ] && ok "nothing fell back to the file" || bad "in the file: $(cat "$file")"

# 2. With hived off, the file holds the same name.
: > "$log"; send
[ "$(field "$file" .project)" = "$name" ] && ok "events.jsonl holds the same name" || bad "file: $(cat "$file")"

# 3. The gate queue is asked with the same name.
toml "[project]\nname = \"$name\"\n\n[checks]\non_stop = \"true\"\n"
printf '{"hook_event_name":"Stop","session_id":"s1"}' \
  | HIVE_PORT="$port" CLAUDE_PROJECT_DIR="$proj" TMPDIR="$work" bash "$here/gate.sh" >/dev/null 2>&1
grep '^/gate {' "$log" > "$work/gate.log"
[ "$(field "$work/gate.log" .project)" = "$name" ] && ok "gate queue gets the same name" || bad "gate: $(cat "$log")"

# 4. Names hived reads whole are sent as it reads them. <label> <hive.toml> <name>
reads() {
  toml "$2"; send "$port"
  [ "$(field "$log" .project)" = "$3" ] && ok "$1" || bad "$1: $(cat "$log" "$work/err")"
}
reads "apostrophe kept" '[project]\nname = "Jack'\''s app"\n' "Jack's app"
reads "comment, CRLF and byte order mark" '\357\273\277[project]\r\nname = "kiln"  # the "new" one\r\n' kiln
reads "only the [project] table's name" '[checks]\nname = "no"\n\n[project]\nname = "yes"\n\n[roles]\nname = "no"\n' yes
reads "leading slash kept" '[project]\nname = "/srv app"\n' '/srv app'
reads "hash and ampersand kept" '[project]\nname = "a # b & c"\n' 'a # b & c'
reads "backslashes left as written, like hived" '[project]\nname = "a\\\\b"\n' 'a\\b'

# 5. A name with a quote, or not in double quotes, is refused: a message, nothing sent or saved.
refused() { # <label> <name line>
  toml "[project]\n"; printf '%s\n' "$2" >> "$proj/hive.toml"
  send "$port"; rc=$?
  send; rc="$rc$?"
  [ "$rc" = 00 ] && [ ! -s "$log" ] && [ ! -e "$file" ] && grep -q 'hive: event not sent: .*name' "$work/err" \
    && ok "$1 refused" || bad "$1: rc=$rc sent=$(cat "$log") file=$(cat "$file" 2>/dev/null) err=$(cat "$work/err")"
}
refused "escaped quote" 'name = "say \"hi\" now"'
refused "escaped quote before a #" 'name = "say \" # hi"'
refused "quote in a single-quoted string" "name = 'say \"hi\"'"
refused "single-quoted string" "name = 'kiln'"

toml '[project]\n'; printf '%s\n' 'name = "say \"hi\""' >> "$proj/hive.toml"
HIVE_PORT="" HIVE_DEFAULT_PORT="$port" CLAUDE_PROJECT_DIR="$proj" bash "$here/event.sh" review.finding 2>&-
[ $? = 0 ] && ok "refused with stderr closed: still exits 0" || bad "stderr closed: non-zero"
toml "[project]\nname = \"$name\"\n"
HIVE_PORT="$port" CLAUDE_PROJECT_DIR="$proj" bash "$here/event.sh" review.finding 2>&-
[ "$(field "$log" .project)" = "$name" ] && ok "event sent with stderr closed" || bad "stderr closed: event lost"

# A gate with a refused name still runs its checks, without a slot, and says so: after the errors
# when they fail, to the person when they pass.
gate() { # <on_stop>
  toml '[project]\n'; printf '%s\n' 'name = "say \"hi\""' '[checks]' "on_stop = \"$1\"" >> "$proj/hive.toml"
  printf '{"hook_event_name":"Stop","session_id":"s2"}' \
    | HIVE_PORT="$port" CLAUDE_PROJECT_DIR="$proj" TMPDIR="$work" bash "$here/gate.sh" >"$work/out" 2>"$work/err"
}
gate "echo BROKEN; exit 1"; rc=$?
[ "$rc" = 2 ] && [ ! -s "$log" ] && head -n 1 "$work/err" | grep -q '^hive gate failed' \
  && tail -n 1 "$work/err" | grep -q 'ran without a slot.*name' && ! grep -q 'event not sent' "$work/err" \
  && ok "failed gate: errors first, then why it had no slot" || bad "failed gate: rc=$rc $(cat "$work/err")"
gate "true"; rc=$?
[ "$rc" = 0 ] && jq -r .systemMessage "$work/out" | grep -q 'ran without a slot.*name' \
  && ok "passed gate tells the person" || bad "passed gate: rc=$rc $(cat "$work/out" "$work/err")"

# 6. No name at all stays quiet.
toml '[project]\nspec = "x"\n'; send "$port"
[ ! -s "$log" ] && [ ! -s "$work/err" ] && ok "no name: skipped quietly" || bad "no name: $(cat "$log" "$work/err")"

exit $fail
