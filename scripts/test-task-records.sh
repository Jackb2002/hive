#!/usr/bin/env bash
# Task records from the hooks and skills (docs/components/handover.md#task-records): the gate and
# event.sh save them to a hived of this test's own, keep them while it is down and send them on
# later, and saving never changes what the gate does. Never touches ~/.hive or port 7473.
# HIVED: the hived to run (default: hived/target/debug/hived). HIVE_TEST_PORT: a free port.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"
fail=0
ok()  { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; fail=1; }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (wanted '$3', got '$2')"; fi; }

hived="${HIVED:-$here/../hived/target/debug/hived}"
[ -x "$hived" ] || hived="$hived.exe"
[ -x "$hived" ] || { echo "FAIL: no hived at $hived (cargo build first, or set HIVED)"; exit 1; }
port="${HIVE_TEST_PORT:-$((20000 + RANDOM % 9000))}"
[ "$port" != 7473 ] || port=20473

work="$(cd "$(mktemp -d)" && pwd -P)"
server=""
stop_server() { [ -z "$server" ] || { kill "$server" 2>/dev/null; wait "$server" 2>/dev/null; }; server=""; }
trap 'stop_server; rm -rf "$work"' EXIT
export HIVE_DB="$work/db/hive.db" HIVE_PORT="$port" TMPDIR="$work/tmp"
unset CLAUDE_PROJECT_DIR CLAUDE_CODE_SESSION_ID HIVE_DEFAULT_PORT
export HIVE_GATE_SLOT="$port"   # no queue for these gates: the queue is not what is tested here
mkdir -p "$work/tmp" "$work/db"
g() { git -c user.email=t@t -c user.name=t -c core.autocrlf=false "$@"; }
native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s' "$1"; fi; }

# Made up, and put together here so that no scanner takes this file for a leak.
secret="ghp""_0123456789abcdefghij"

main="$work/proj"; wt="$main/.claude/worktrees/t1"
mkdir -p "$main"; cd "$main" || exit 1
g init -q -b main .
printf '.claude/\n.hive/\n' > .gitignore
cat > hive.toml <<TOML
[project]
name = "records"

[checks]
on_stop = "test ! -e broken || { echo THE-FAILURE $secret; exit 1; }"
max_stop_retries = 1
TOML
g add -A; g commit -qm init
g worktree add -q "$wt" -b t1-wt

# The board: T1 claimed by the worktree's branch.
rpc() { printf '{"jsonrpc":"2.0","id":%s,"method":"tools/call","params":{"name":"%s","arguments":%s}}\n' "$1" "$2" "$3"; }
# answered <id>: waits for that answer, however busy the machine is.
answered() { for _ in $(seq 300); do grep -q "\"id\":$1[,}]" "$work/mcp.log" && return 0; sleep 0.1; done; return 1; }
: > "$work/mcp.log"
{
  printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}'
  printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/initialized"}'
  rpc 2 add_task '{"title":"Sample"}'
  answered 2
  rpc 3 claim_task '{"id":"T1","agent":"implementer","level":"senior","branch":"t1-wt"}'
  answered 3
} | "$hived" --mcp >> "$work/mcp.log" 2>/dev/null
grep '"id":3[,}]' "$work/mcp.log" | grep -q '"isError":false' || { echo "FAIL: couldn't set the board up"; cat "$work/mcp.log"; exit 1; }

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
newest() { api "/api/projects/records/records/$(api "/api/projects/records/records?kind=$1" | jq -r '.records[0].id' | tr -d '\r')"; }

# hook <event> <cwd> [extra json]: one gate as the app runs it. Sets rc, out, err.
hook() {
  local json
  json="$(MSYS2_ARG_CONV_EXCL='*' jq -cn --arg e "$1" --arg c "$(native "$2")" \
    '{hook_event_name: $e, session_id: "s1", cwd: $c}')"
  json="$(jq -cn --argjson x "$json" --argjson y "${3:-{\}}" '$x + $y')"
  printf '%s' "$json" | CLAUDE_PROJECT_DIR="$main" bash "$here/gate.sh" > "$work/out" 2> "$work/err"; rc=$?
  out="$(cat "$work/out")"; err="$(cat "$work/err")"
}
says() { jq -cn --arg m "$1" '{last_assistant_message: $m}'; }
long="$(printf 'and it was checked. %.0s' $(seq 15))"

start_server

# A failed check.
touch "$wt/broken"
hook Stop "$wt"
check "a failing gate still blocks" "$rc" 2
check "it writes nothing to stdout" "$out" ""

up_err="$(grep -v "^hive gate: " <<<"$err")"
case "$err" in "hive gate failed (attempt 1 of 1):"*"THE-FAILURE $secret"*) ok "its errors are as before" ;; *) bad "stderr: $err" ;; esac
check "the failure is kept" "$(count check)" 1
r="$(newest check)"
check "without its secret, as the claim's role and level" \
  "$(jq -r '[.task, .role, .level, .branch, (.text | contains("THE-FAILURE [removed]")), (.text | contains("ghp_"))] | join(" ")' <<<"$r" | tr -d '\r')" \
  "T1 implementer senior t1-wt true false"
hook Stop "$wt"
check "the gate gives up as before" "$rc" 0
check "and that attempt is kept too" "$(count check)" 2

# Reports and reviews.
rm "$wt/broken"
hook Stop "$wt" "$(says "**T1** is built. $long")"
check "a passing gate lets the stop through" "$rc/$out" "0/"
check "the report is kept" "$(count report)" 1
hook Stop "$wt" "$(says "T1 is built.")"
hook Stop "$wt" "$(says "Here is where I am. $long")"
hook Stop "$wt" "$(says "T2 is built. $long")"
check "a short message, other talk and another task's aren't reports" "$(count report)" 1
hook Stop "$wt" "$(says "

## 1. T1, branch t1-wt: built again. $long")"
check "a heading or a number before the id is still a report" "$(count report)" 2
hook SubagentStop "$wt" "$(jq -cn --arg m "No findings. Key $secret" '{agent_type: "hive:reviewer", agent_id: "r1", last_assistant_message: $m}')"
check "the reviewer's answer is kept" "$(count review)" 1
check "as the reviewer's, clean" "$(newest review | jq -r '.role + " " + .text' | tr -d '\r')" "reviewer No findings. Key [removed]"
hook SubagentStop "$wt" '{"agent_type":"Explore","agent_id":"e1","last_assistant_message":"looked around"}'
check "another agent's isn't" "$(count review)" 1

# The skills' way in.
printf 'Hive : T1\nthe brief\n' > "$work/brief.md"
say="$(cd "$main" && bash "$here/event.sh" record brief T1 "$work/brief.md")"; rc=$?
check "event.sh says it saved" "$rc/$say" "0/hive: record saved"
check "the brief is kept, as the organiser's" "$(newest brief | jq -r '.role + " " + .level + " " + (.text | split("\n")[1])' | tr -d '\r')" "organiser lead the brief"
(cd "$main" && bash "$here/event.sh" record brief T1 "$work/nothing.md" >/dev/null); check "no file is a failure" $? 1
(cd "$main" && bash "$here/event.sh" record note T1 "$work/brief.md" >/dev/null 2>&1); check "an unknown kind is a failure" $? 1
(cd "$main" && echo x | bash "$here/event.sh" record check >/dev/null); check "a text with no task is a failure" $? 1
{ for i in $(seq 40000); do echo "line $i of a very long output"; done; } \
  | (cd "$main" && bash "$here/event.sh" record check T1 - organiser lead >/dev/null)
r="$(newest check)"
check "a text over a megabyte is saved, cut and saying so" \
  "$(jq -r '[.cut, (.text | startswith("[hive cut the start of this text before sending")), (.text | contains("line 40000 of"))] | join(" ")' <<<"$r" | tr -d '\r')" \
  "true true true"

# hived down: nothing waits or fails for it.
stop_server
spool="$main/.git/hive-hooks/records"
touch "$wt/broken"
began=$SECONDS
hook Stop "$wt"
check "with hived down the gate still blocks" "$rc" 2
check "with the same errors" "$(grep -v "^hive gate: " <<<"$err")" "$up_err"
[ $((SECONDS - began)) -lt 60 ] && ok "and doesn't wait for it" || bad "it took $((SECONDS - began))s"
rm "$wt/broken"
hook Stop "$wt" "$(says "T1 was built while hived was down. $long")"
check "with hived down a stop goes through" "$rc/$out" "0/"
say="$(cd "$main" && echo "a later brief" | bash "$here/event.sh" record brief T1)"; rc=$?
check "event.sh says it will send later" "$rc/$say" "3/hive: record kept to send later: hived can't take it now"
kept=("$spool"/*.json)
check "three are kept in .git" "${#kept[@]}" 3
check "git doesn't see them" "$(g -C "$main" status --porcelain)" ""
if can_unreadable; then
  check "only their owner reads them" "$(find "$spool" -type f -perm -044 | wc -l | tr -d ' ')" 0
fi

start_server
check "nothing was sent meanwhile" "$(count check)/$(count report)" 3/2
(cd "$main" && echo "after it came back" | bash "$here/event.sh" record brief T1 >/dev/null)
check "the next save sends what was kept" "$(count check)/$(count report)/$(count brief)" 4/3/3
check "and empties the folder" "$(find "$spool" -type f | wc -l | tr -d ' ')" 0

# A hived without the route keeps them too; the scratch rule is hive_post's.
stop_server
if [ -n "$PY" ]; then
  "$PY" - "$port" <<'PY' &
import sys, http.server
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get('Content-Length', 0)))
        self.send_response(404); self.send_header('Content-Length', '0'); self.end_headers()
    def log_message(self, *a): pass
http.server.HTTPServer(('127.0.0.1', int(sys.argv[1])), H).serve_forever()
PY
  server=$!
  for _ in $(seq 100); do curl -q -s -o /dev/null --noproxy '*' -X POST "http://127.0.0.1:$port/records" && break; sleep 0.1; done
  (cd "$main" && echo "for an older hived" | bash "$here/event.sh" record brief T1 >/dev/null); check "404 keeps it for later" $? 3
  stop_server
fi
rm -rf "$spool"
(cd "$main" && echo x | env -u HIVE_PORT HIVE_DEFAULT_PORT=1 bash "$here/event.sh" record brief T1 >/dev/null); check "a scratch project without HIVE_PORT sends nothing" $? 1
check "and keeps nothing" "$(ls "$spool" 2>/dev/null | wc -l | tr -d ' ')" 0

# The spool's limit.
mkdir -p "$spool"; for i in $(seq 100 310); do : > "$spool/1000000000-$i.json"; done
(cd "$main" && echo x | bash "$here/event.sh" record brief T1 >/dev/null)
check "no more than 200 are kept" "$(find "$spool" -type f | wc -l | tr -d ' ')" 200

exit $fail
