#!/usr/bin/env bash
# T30 edge tests: the scripts' reading of [project] name against hived's, on odd hive.toml content,
# and odd names, data and hook input through the hooks. A dummy listener stands in for hived; every
# scratch project sets HIVE_PORT to a dummy port, never 7473. Needs git, jq, curl and Python 3.
# Known differences from hived, not covered: a comment after `[project]`, two byte order marks,
# and a file that isn't UTF-8.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"; need_python
source "$here/events.sh"
fail=0
ok()   { echo "PASS: $1"; }
bad()  { echo "FAIL: $1"; fail=1; }
note() { echo "NOTE: $1"; }
skip() { echo "SKIP: $1"; }

unset HIVE_PORT HIVE_DEFAULT_PORT HIVE_GATE_SLOT HIVE_GATE_WAIT CLAUDE_PROJECT_DIR

work="$(mktemp -d)" || { echo "FAIL: no temp dir"; exit 1; }
lpid=""
trap '[ -n "$lpid" ] && kill "$lpid" 2>/dev/null; wait "$lpid" 2>/dev/null; rm -rf "$work"' EXIT

# ---- dummy hived: appends "<path> <body>" to the log for each UTF-8 JSON body, answers 202 (and
# grants a gate its slot); anything else gets 400.
log="$work/hived.log"; : > "$log"
"$PY" -I - "$work/port" "$log" <<'PY' &
import sys, json, http.server
pf, log = sys.argv[1], sys.argv[2]
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', 0)))
        try:
            json.loads(body.decode('utf-8'))
            with open(log, 'ab') as f:
                f.write(self.path.encode() + b' ' + body.strip() + b'\n')
            code, out = 202, b'{"granted":true,"position":0,"since":1}'
        except ValueError:
            code, out = 400, b'{}'
        self.send_response(code)
        self.send_header('Content-Length', str(len(out)))
        self.end_headers()
        self.wfile.write(out)
    def log_message(self, *a):
        pass
s = http.server.HTTPServer(('127.0.0.1', 0), H)
with open(sys.argv[1], 'w') as f:
    f.write(str(s.server_address[1]))
s.serve_forever()
PY
lpid=$!
for _ in $(seq 50); do [ -s "$work/port" ] && break; sleep 0.1; done
port="$(cat "$work/port" 2>/dev/null)"
[ -n "$port" ] && [ "$port" != 7473 ] || { bad "dummy listener did not start"; exit 1; }

# A port with nothing listening (found free, then released).
dead="$("$PY" -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
[ -n "$dead" ] && [ "$dead" != 7473 ] && [ "$dead" != "$port" ] || { bad "no free dead port"; exit 1; }

# ---- helpers
N=$'\n'; CR=$'\r'; TAB=$'\t'
B=$'\357\273\277'                     # byte order mark
NBSP=$'\302\240'
LS=$'\342\200\250'                    # U+2028
NA=$'Caf\303\251 \346\227\245\360\237\230\200'   # Café 日 😀
LONG="$(head -c 5000 /dev/zero | tr '\0' k)"

pn=0; proj=""
newproj() { pn=$((pn + 1)); proj="$work/p$pn"; mkdir -p "$proj"; }
# settoml <text>: the project's hive.toml (raw bytes); clears its .hive and the listener's log.
settoml() { printf '%s' "$1" > "$proj/hive.toml"; rm -rf "$proj/.hive"; : > "$log"; }
# evt <port> <kind> [data] [task]: event.sh in $proj with both port variables at <port>.
# stdout and stderr go to $work/out and $work/err. Returns event.sh's status.
evt() {
  [[ "$1" =~ ^[0-9]+$ ]] && [ "$1" != 7473 ] || { bad "refusing port '$1'"; return 1; }
  local p="$1"; shift
  HIVE_PORT="$p" HIVE_DEFAULT_PORT="$p" CLAUDE_PROJECT_DIR="$proj" \
    bash "$here/event.sh" "$@" >"$work/out" 2>"$work/err" </dev/null
}
# in_proc <port> <data> <hook-input> <task>: hive_event from a subshell, as a hook calls it.
in_proc() {
  [[ "$1" =~ ^[0-9]+$ ]] && [ "$1" != 7473 ] || { bad "refusing port '$1'"; return 1; }
  (
    export CLAUDE_PROJECT_DIR="$proj" HIVE_PORT="$1"
    source "$here/lib.sh"; source "$here/events.sh"
    input="$3"
    hive_event review.finding "$2" "" "" "$4"
  ) >"$work/out" 2>"$work/err" </dev/null
}
# jqf <file> <filter>: the first JSON value of a file (a log line may start with "/events ").
jqf() { sed -n '1s/^[^{]*//p' "$1" 2>/dev/null | jq -r "$2" 2>/dev/null | tr -d '\r'; }
# gate_run <session>: gate.sh on a Stop input, dummy port; stdout/stderr in $work/gout, $work/gerr.
gate_run() {
  printf '{"hook_event_name":"Stop","session_id":"%s"}' "$1" \
    | HIVE_PORT="$port" HIVE_DEFAULT_PORT="$port" CLAUDE_PROJECT_DIR="$proj" TMPDIR="$work" \
      bash "$here/gate.sh" >"$work/gout" 2>"$work/gerr"
}

# ---- 1. accented names reach the dummy hived whole, and the file fallback keeps them
names=( $'Caf\303\251' $'\305\201\303\263d\305\272' $'\346\227\245\346\234\254\350\252\236' \
        $'\360\237\230\200 rocket' $'e\314\201t\303\251' $'Stra\303\237e' \
        $'\320\237\321\200\320\270\320\262\320\265\321\202' $'\330\247\331\204\330\265' \
        $'a\342\200\215b' $'x\342\200\250y' $'\316\251' )
i=0
for nm in "${names[@]}"; do
  i=$((i + 1)); newproj
  settoml "[project]${N}name = \"$nm\"${N}"
  evt "$port" review.finding; rc=$?
  got="$(jqf "$log" .project)"
  if [ "$rc" = 0 ] && [ "$got" = "$nm" ] && [ ! -e "$proj/.hive/events.jsonl" ]; then
    ok "accented name $i reaches hived whole"
  else
    bad "accented name $i: rc=$rc got=$(printf '%s' "$got" | od -An -c | head -n 2) err=$(cat "$work/err")"
  fi
  settoml "[project]${N}name = \"$nm\"${N}"
  evt "$dead" review.finding; rc=$?
  got="$(jqf "$proj/.hive/events.jsonl" .project)"
  [ "$rc" = 0 ] && [ "$got" = "$nm" ] && ok "accented name $i in the file when hived is down" \
    || bad "accented name $i, file fallback: rc=$rc got=$got"
done

# ---- 2. the readers compare: hive_project_name (scripts) against hived's project_name, on odd
# hive.toml content. Each case is written as raw bytes; the verdicts come from the Python port
# below (hived/src/mcp/project.rs: BOM stripped once, lines(), split_once('='), first '"').
rdn=0; RDF=""; : > "$work/reader.txt"
rcase() { # <label> <bytes>
  rdn=$((rdn + 1)); RDF="$work/rd$rdn.toml"; printf '%s' "$2" > "$RDF"; reader_row "$1"
}
reader_row() {
  HIVE_TOML="$RDF"
  local nm r
  nm="$(hive_project_name)"; r=$?
  printf '%s|%s|%s|%s\n' "$rdn" "$1" "$r" "$nm" >> "$work/reader.txt"
}
rcase "plain" "[project]${N}name = \"kiln\"${N}"
rcase "byte order mark" "${B}[project]${N}name = \"kiln\"${N}"
rcase "CRLF line ends" "[project]${CR}${N}name = \"kiln\"${CR}${N}"
rcase "spaces after the value" "[project]${N}name = \"kiln\"   ${N}"
rcase "tab indents and separators" "${TAB}[project]${N}${TAB}name${TAB}=${TAB}\"kiln\"${N}"
rcase "spaces after the header" "[project]   ${N}name = \"kiln\"${N}"
rcase "array of tables" "[[project]]${N}name = \"kiln\"${N}"
rcase "sub-table" "[project.x]${N}name = \"kiln\"${N}"
rcase "name before any table" "name = \"kiln\"${N}[project]${N}"
rcase "commented-out name" "[project]${N}# name = \"kiln\"${N}"
rcase "no spaces around equals" "[project]${N}name=\"kiln\"${N}"
rcase "two name keys" "[project]${N}name = \"first\"${N}name = \"second\"${N}"
rcase "name in checks, then project" "[checks]${N}name = \"no\"${N}${N}[project]${N}name = \"yes\"${N}"
rcase "empty name" "[project]${N}name = \"\"${N}"
rcase "no name" "[project]${N}spec = \"x\"${N}"
rcase "junk after closing quote" "[project]${N}name = \"kiln\" junk${N}"
rcase "two quoted strings" "[project]${N}name = \"a\" \"b\"${N}"
rcase "unquoted value" "[project]${N}name = kiln${N}"
rcase "single-quoted value" "[project]${N}name = 'kiln'${N}"
rcase "triple-quoted value" "[project]${N}name = \"\"\"kiln\"\"\"${N}"
rcase "escaped quote" '[project]'"$N"'name = "a\"b"'"$N"
rcase "escaped backslash at the end" '[project]'"$N"'name = "a\\"'"$N"
rcase "odd backslash at the end" '[project]'"$N"'name = "a\"'"$N"
rcase "backslash n kept literal" '[project]'"$N"'name = "a\nb"'"$N"
rcase "hash inside the name" "[project]${N}name = \"a # b\"${N}"
rcase "comment with quotes after" "[project]${N}name = \"kiln\" # the \"new\" one${N}"
rcase "accents, CJK and emoji" "[project]${N}name = \"${NA}\"${N}"
rcase "non-breaking space inside quotes" "[project]${N}name = \"${NBSP}kiln\"${N}"
rcase "padding inside quotes" "[project]${N}name = \"  kiln  \"${N}"
rcase "byte order mark inside the name" "[project]${N}name = \"ki${B}ln\"${N}"
rcase "tab inside the name" "[project]${N}name = \"a${TAB}b\"${N}"
rcase "U+2028 inside the name" "[project]${N}name = \"x${LS}y\"${N}"
rcase "old Mac line ends only" "[project]${CR}name = \"kiln\"${CR}"
rcase "capital Name key" "[project]${N}Name = \"kiln\"${N}"
rcase "name in an inline table" "project = { name = \"kiln\" }${N}"
rcase "shell text in the name" '[project]'"$N"'name = "$(touch '"$work"'/pwned) `x` * ; | $HOME"'"$N"
rcase "long name" "[project]${N}name = \"${LONG}\"${N}"
rcase "key with a prefix" "[project]${N}xname = \"kiln\"${N}"
rcase "value that looks like a header" "[project]${N}name = \"[project]\"${N}"
rcase "name after a checks table with a name" "[checks]${N}on_stop = \"x\"${N}[project]${N}name = \"kiln\" # ok${N}"
rdn=$((rdn + 1)); RDF="$work/rd$rdn.toml"
if command -v iconv >/dev/null 2>&1 && printf '[project]\nname = "kiln"\n' | iconv -f UTF-8 -t UTF-16 > "$RDF" 2>/dev/null && [ -s "$RDF" ]; then
  reader_row "UTF-16 with byte order mark"
else
  rdn=$((rdn - 1)); skip "UTF-16 hive.toml case (no iconv)"
fi

verdicts="$work/verdicts.txt"
if ! "$PY" -I - "$work" "$work/reader.txt" > "$verdicts" <<'PY'
import os, sys
cdir, rfile = sys.argv[1], sys.argv[2]

def hived(raw):
    """hived's project_name on the file's bytes: the name as bytes, None, or b'ERR' (not UTF-8:
    hived's read_to_string fails and the project is not found)."""
    try:
        text = raw.decode('utf-8')
    except UnicodeDecodeError:
        return b'ERR'
    text = text.lstrip('\ufeff')
    lines = text.split('\n')
    if lines and lines[-1] == '':
        lines.pop()
    in_project = False
    for line in lines:
        if line.endswith('\r'):
            line = line[:-1]
        line = line.strip()
        if line.startswith('['):
            in_project = (line == '[project]')
            continue
        if not in_project or '=' not in line:
            continue
        key, value = line.split('=', 1)
        if key.strip() != 'name':
            continue
        value = value.strip()
        if not value.startswith('"'):
            return None
        end = value[1:].find('"')
        if end < 0:
            return None
        name = value[1:1 + end]
        return name.encode('utf-8') if name else None
    return None

seen = 0
for row in open(rfile, 'rb').read().split(b'\n'):
    if not row:
        continue
    idx, label, rc, name = row.split(b'|', 3)
    seen += 1
    label = label.decode('ascii')
    raw = open(os.path.join(cdir, 'rd%s.toml' % idx.decode('ascii')), 'rb').read()
    h = hived(raw)
    if rc == b'3':
        if h in (None, b'ERR', b''):
            print('PASS|%s (refused)' % label)
        else:
            print('NOTE|%s|refused, but hived reads %s' % (label, ascii(h)))
    elif rc == b'0' and name:
        if h == name:
            print('PASS|%s' % label)
        else:
            print('FAIL|%s|script sends %s, hived reads %s' % (label, ascii(name), ascii(h)))
    elif rc == b'0':
        if h in (None, b'ERR', b''):
            print('PASS|%s (no name)' % label)
        else:
            print('FAIL|%s|script reads no name, hived reads %s' % (label, ascii(h)))
    else:
        print('FAIL|%s|reader exit status %s' % (label, rc.decode('ascii')))
print('COUNT|%d' % seen)
PY
then
  bad "reader comparison did not run"
fi
count="$(sed -n 's/^COUNT|//p' "$verdicts" 2>/dev/null)"
[ "$count" = "$rdn" ] || bad "reader comparison covered ${count:-0} of $rdn cases"
while IFS='|' read -r kind label detail; do
  case "$kind" in
    PASS) ok "reader: $label" ;;
    FAIL) bad "reader: $label: $detail" ;;
    NOTE) note "reader: $label: $detail" ;;
  esac
done < "$verdicts"
[ ! -e "$work/pwned" ] && ok "shell text in a name is not run" || bad "shell text in a name was run"

# ---- 3. names through event.sh: quotes refused (nothing sent or saved, exit 0), odd names sent
newproj
for nm in 'say \"hi\"' 'a\"b' 'ab\" junk'; do
  settoml "[project]${N}name = \"$nm\"${N}"
  evt "$port" review.finding; rc=$?
  evt "$dead" review.finding; rc2=$?
  if [ "$rc" = 0 ] && [ "$rc2" = 0 ] && [ ! -s "$log" ] && [ ! -e "$proj/.hive/events.jsonl" ] \
     && grep -q 'event not sent' "$work/err"; then
    ok "refused, not cut short: $nm"
  else
    bad "refusal of $nm: rc=$rc/$rc2 sent=$(cat "$log") file=$(cat "$proj/.hive/events.jsonl" 2>/dev/null) err=$(cat "$work/err")"
  fi
done

settoml "[project]${N}name = \"$LONG\"${N}"
evt "$port" review.finding; rc=$?
got="$(jqf "$log" .project)"
[ "$rc" = 0 ] && [ "$got" = "$LONG" ] && ok "5000-character name sent whole" \
  || bad "5000-character name: rc=$rc length=${#got}"

meta_name='$(touch '"$work"'/pwned) `x` * ; | $HOME'
settoml "[project]${N}name = \"${meta_name}\"${N}"
evt "$port" review.finding; rc=$?
got="$(jqf "$log" .project)"
[ "$rc" = 0 ] && [ "$got" = "$meta_name" ] && [ ! -e "$work/pwned" ] && ok "shell text in a name sent literally, not run" \
  || bad "shell text name: rc=$rc got=$got pwned=$([ -e "$work/pwned" ] && echo yes || echo no)"

# ---- 4. non-ASCII data and hook input, through hive_event and through event.sh
newproj; settoml "[project]${N}name = \"$NA\"${N}"
: > "$log"
in_proc "$port" "{\"text\":\"${NA} Łódź\"}" "{\"session_id\":\"s-${NA}\"}" "T9"; rc=$?
text="$(jqf "$log" .data.text)"; sess="$(jqf "$log" .session)"; task="$(jqf "$log" .task)"
if [ "$rc" = 0 ] && [ "$text" = "${NA} Łódź" ] && [ "$sess" = "s-${NA}" ] && [ "$task" = T9 ]; then
  ok "non-ASCII data, session and task reach hived intact (hive_event)"
else
  bad "hive_event non-ASCII: rc=$rc data=$text session=$sess task=$task"
fi
: > "$log"
evt "$port" review.finding "{\"text\":\"${NA}\"}" "$NA"; rc=$?
text="$(jqf "$log" .data.text)"; task="$(jqf "$log" .task)"
[ "$rc" = 0 ] && [ "$text" = "$NA" ] && [ "$task" = "$NA" ] && ok "non-ASCII data and task through event.sh arguments reach hived intact" \
  || bad "event.sh non-ASCII: rc=$rc data=$text task=$task err=$(cat "$work/err")"

# ---- 5. gate.sh with a refused name still runs the checks; with an accented name it reports
newproj; git -C "$proj" init -q; : > "$proj/dirty.txt"
settoml '[project]'"$N"'name = "say \"hi\""'"$N"'[checks]'"$N"'on_stop = "touch ran.marker; echo BROKEN >&2; exit 1"'"$N"
gate_run ga; rc=$?
if [ "$rc" = 2 ] && [ -e "$proj/ran.marker" ] && grep -q BROKEN "$work/gerr" \
   && grep -q 'ran without a slot' "$work/gerr" && [ ! -s "$log" ]; then
  ok "refused name: gate runs the failing check and blocks (exit 2), nothing sent"
else
  bad "gate refused name failing: rc=$rc marker=$([ -e "$proj/ran.marker" ] && echo yes || echo no) sent=$(cat "$log") err=$(cat "$work/gerr")"
fi

settoml '[project]'"$N"'name = "say \"hi\""'"$N"'[checks]'"$N"'on_stop = "touch ran.marker; exit 0"'"$N"
rm -f "$proj/ran.marker"
gate_run gb; rc=$?
[ "$rc" = 0 ] && [ -e "$proj/ran.marker" ] && ok "refused name: passing check runs and the gate lets the stop through" \
  || bad "gate refused name passing: rc=$rc marker=$([ -e "$proj/ran.marker" ] && echo yes || echo no) err=$(cat "$work/gerr")"

settoml '[project]'"$N"'name = "'"$NA"'"'"$N"'[checks]'"$N"'on_stop = "exit 1"'"$N"
gate_run gc; rc=$?
gd="$(sed -n 's#^/events ##p' "$log" | jq -r 'select(.kind == "gate.run") | .project' 2>/dev/null | tr -d '\r')"
[ "$rc" = 2 ] && [ "$gd" = "$NA" ] && ok "accented name: gate.run event carries the whole name" \
  || bad "gate accented name: rc=$rc gate.run project=$gd err=$(cat "$work/gerr")"

# ---- 6. hooks exit 0 on a refused name (lifecycle.sh records events too)
settoml '[project]'"$N"'name = "say \"hi\""'"$N"
for ev in SessionStart SubagentStart; do
  printf '{"hook_event_name":"%s","session_id":"x","source":"startup","agent_type":"reviewer"}' "$ev" \
    | HIVE_PORT="$port" HIVE_DEFAULT_PORT="$port" CLAUDE_PROJECT_DIR="$proj" bash "$here/lifecycle.sh" >"$work/out" 2>"$work/err"
  rc=$?
  [ "$rc" = 0 ] && [ ! -s "$log" ] && [ ! -s "$work/out" ] && ok "lifecycle $ev with a refused name: exit 0, quiet, nothing sent" \
    || bad "lifecycle $ev: rc=$rc sent=$(cat "$log") out=$(cat "$work/out")"
done

[ "$fail" = 0 ] && echo "all edge checks passed" || echo "some edge checks failed"
exit $fail
