#!/usr/bin/env bash
# T11: hostile-input tests for the hook scripts (lifecycle.sh, gate.sh, post-edit.sh, events.sh).
# Companion to test-scratch-events-edge.sh. Same PASS/FAIL output; exit 1 on any failure.
# Rules this file keeps:
# - No hook reaches a listener. curl is replaced on PATH by a stub that logs the port of each POST
#   and answers 200 only for STUB_OK_PORT. No socket is opened, so port 7473 is never contacted.
# - Every hook runs under `env -i`, so the caller's HIVE_PORT, HIVE_DEFAULT_PORT and
#   CLAUDE_PROJECT_DIR never leak in. HIVE_DEFAULT_PORT=9 unless a check says otherwise.
# - Projects live under mktemp (scratch) or $HOME/hive-t11-hostile.XXXXXX (real). Both are removed.
# - Gate counters go to per-check folders under the mktemp root, never the system /tmp.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"; need_python
pass=0; fail=0; skipped=0
ok()   { pass=$((pass+1)); echo "PASS: $1"; }
bad()  { fail=$((fail+1)); echo "FAIL: $1"; }
skip() { skipped=$((skipped+1)); echo "SKIP: $1"; }

work="$(mktemp -d)"
home_root="$(mktemp -d "$HOME/hive-t11-hostile.XXXXXX")"
cleanup() {
  chmod -R u+rwx "$work" "$home_root" 2>/dev/null
  rm -rf "$work" "$home_root"
}
trap cleanup EXIT
[ -n "$HOME" ] && [ -d "$HOME" ] || { echo "FAIL: HOME unusable"; exit 1; }
command -v jq >/dev/null && command -v git >/dev/null || { echo "FAIL: jq and git are needed"; exit 1; }

# A UTF-8 locale for the multibyte checks (bash counts characters only under UTF-8).
LOCALE_UTF8=""
for l in en_US.UTF-8 en_US.utf8 C.UTF-8; do
  locale -a 2>/dev/null | grep -qix "$l" && { LOCALE_UTF8="$l"; break; }
done
# What this system can do (testlib.sh): checks that need more are skipped with the reason.
RO=""; can_readonly && RO=1
LINKS=""; can_symlink && LINKS=1
FSIZE=""; can_limit_file_size && FSIZE=1
NO_RO="(chmod doesn't stop writes here: Windows, or running as root)"
NO_LINKS="(this system can't make symlinks)"
NO_FSIZE="(no file size limit here to stand in for a full disk)"

# ---- stub curl ----------------------------------------------------------------
stub="$work/bin"; CURL_LOG="$work/curl.log"; mkdir -p "$stub"; : > "$CURL_LOG"
cat > "$stub/curl" <<SH
#!/bin/bash
# Stub curl: logs the port of each POST, never connects.
url=""; for a in "\$@"; do case "\$a" in http://*) url="\$a" ;; esac; done
port="\${url#http://127.0.0.1:}"; port="\${port%/events}"
echo "\$port" >> "$CURL_LOG"
if [ -n "\${STUB_OK_PORT:-}" ] && [ "\$port" = "\$STUB_OK_PORT" ]; then printf 200; else printf 000; fi
SH
chmod +x "$stub/curl"
[ "$(PATH="$stub:$PATH" command -v curl)" = "$stub/curl" ] || { echo "FAIL: stub curl is not first on PATH"; exit 1; }

# ---- helpers --------------------------------------------------------------------
# A per-process file size limit. bash 3.2 accepts `ulimit -f` but does not enforce it, so the
# limit is set by Python (resource.setrlimit, then exec): writes past it fail with EFBIG, like a
# full disk, and the hook carries on. T11_FSIZE is the limit in bytes.
RLIMIT_PY='import resource,os,sys; n=int(os.environ["T11_FSIZE"]); resource.setrlimit(resource.RLIMIT_FSIZE,(n,n)); os.execvp(sys.argv[1], sys.argv[1:])'

# run <cwd> <script> <stdin-json> [VAR=value ...]: one hook run under env -i. Sets RC.
# Knobs: NO_DEFPORT=1 leaves HIVE_DEFAULT_PORT unset; ULIMIT_F=n caps file writes at n*512 bytes;
# RUN_TMPDIR is the run's TMPDIR; LOCALE is the run's LC_ALL; STUB_OK_PORT is the one port the
# stub answers 200 for.
run() {
  local cwd="$1" script="$2" json="$3"; shift 3
  local defport="HIVE_DEFAULT_PORT=9" tdir="${RUN_TMPDIR:-$work/tmp}" fsize=0 lim=()
  [ -n "${NO_DEFPORT:-}" ] && defport=""
  [ -n "${ULIMIT_F:-}" ] && { fsize=$(( ULIMIT_F * 512 )); lim=("$PY" -c "$RLIMIT_PY"); }
  mkdir -p "$tdir" 2>/dev/null
  : > "$CURL_LOG"
  (
    cd "$cwd" && printf '%s' "$json" | env -i PATH="$stub:$PATH" HOME="$HOME" TMPDIR="$tdir" \
      LC_ALL="${LOCALE:-C}" STUB_OK_PORT="${STUB_OK_PORT:-}" ${defport:+$defport} \
      CLAUDE_PROJECT_DIR="$cwd" T11_FSIZE="$fsize" "$@" "${lim[@]}" bash "$here/$script"
  ) >/dev/null 2>"$work/err.txt"
  RC=$?
}

mk_proj() { mkdir -p "$1" && printf '[project]\nname = "t11-hostile"\n' > "$1/hive.toml" && printf '%s\n' "$1"; }
# mk_gate <dir> <toml text>: a git project with one dirty file and the given hive.toml.
mk_gate() { mkdir -p "$1" && printf '%s' "$2" > "$1/hive.toml" && ( cd "$1" && git init -q && echo dirty > f.txt ) && printf '%s\n' "$1"; }
GATE_TOML=$'[project]\nname = "t11-hostile"\non_stop = "false"\nmax_stop_retries = 1\n'
START='{"hook_event_name":"SessionStart","session_id":"t11-start","source":"startup"}'
STOP_JSON() { printf '{"hook_event_name":"Stop","session_id":"%s"}' "$1"; }

# lines_valid <file>: absent or empty is fine; every line, including a last line with no newline,
# must be one JSON object.
lines_valid() {
  [ -f "$1" ] && [ -s "$1" ] || return 0
  local l
  while IFS= read -r l || [ -n "$l" ]; do
    printf '%s' "$l" | jq -e 'type == "object"' >/dev/null 2>&1 || return 1
  done < "$1"
}

# verdict <label> <want-rc> <want-attempted-POST yes|no> <want-file yes|no> <events file> [port]
verdict() {
  local label="$1" wrc="$2" wpost="$3" wfile="$4" f="$5" wport="${6:-}" probs="" post=no file=no
  [ -s "$CURL_LOG" ] && post=yes
  [ -n "$wport" ] && { grep -qx "$wport" "$CURL_LOG" || probs="$probs no-attempt-to-port-$wport"; }
  [ -f "$f" ] && [ -s "$f" ] && file=yes
  [ "$RC" = "$wrc" ] || probs="$probs rc=$RC(want $wrc)"
  [ "$post" = "$wpost" ] || probs="$probs attempted=$post(want $wpost)"
  [ "$file" = "$wfile" ] || probs="$probs file=$file(want $wfile)"
  [ "$file" = yes ] && { lines_valid "$f" || probs="$probs bad-json-line"; }
  if [ -z "$probs" ]; then ok "$label"; else bad "$label:$probs"; fi
}

pysid() { PYTHONIOENCODING=utf-8 "$PY" -c "import sys; sys.stdout.write($1)"; }

# ==== P. port selection (stub curl; nothing is sent) ==========================
echo "== P. port selection =="
P_REAL="$(mk_proj "$home_root/p-real")"
P_SCR="$(mk_proj "$work/p-scratch")"

NO_DEFPORT=1 run "$P_REAL" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_REAL"
verdict "P1 real, HIVE_DEFAULT_PORT unset: attempts the 7473 default, file on failure" 0 yes yes "$P_REAL/.hive/events.jsonl" 7473

NO_DEFPORT=1 run "$P_REAL" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_REAL" HIVE_DEFAULT_PORT=
verdict "P2 real, HIVE_DEFAULT_PORT empty: no attempt, file" 0 no yes "$P_REAL/.hive/events.jsonl"

rm -rf "$P_REAL/.hive"; STUB_OK_PORT=9999 run "$P_REAL" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_REAL" HIVE_DEFAULT_PORT=9999
verdict "P3 real, HIVE_DEFAULT_PORT=9999 answers 2xx: POST, no file" 0 yes no "$P_REAL/.hive/events.jsonl" 9999

run "$P_SCR" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_SCR" HIVE_PORT=
verdict "P4 scratch, HIVE_PORT empty: no attempt, file" 0 no yes "$P_SCR/.hive/events.jsonl"

rm -rf "$P_SCR/.hive"; STUB_OK_PORT=9999 run "$P_SCR" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_SCR" HIVE_PORT=9999
verdict "P5 scratch, explicit HIVE_PORT=9999 answers 2xx: POST, no file" 0 yes no "$P_SCR/.hive/events.jsonl" 9999

run "$P_REAL" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_REAL" HIVE_DEFAULT_PORT=99999
verdict "P6 real, HIVE_DEFAULT_PORT=99999 (out of range): attempt fails, file" 0 yes yes "$P_REAL/.hive/events.jsonl" 99999

run "$P_REAL" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_REAL" HIVE_DEFAULT_PORT="9 "
verdict "P7 real, HIVE_DEFAULT_PORT='9 ' (trailing space): no attempt, file" 0 no yes "$P_REAL/.hive/events.jsonl"

run "$P_REAL" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$P_REAL" HIVE_PORT=99999999999999999999
verdict "P8 real, HIVE_PORT with 20 digits: attempt fails, file, exit 0" 0 yes yes "$P_REAL/.hive/events.jsonl" 99999999999999999999
rm -rf "$P_REAL/.hive" "$P_SCR/.hive"

# ==== H. lifecycle.sh with .hive as a file, read-only, full, or a dangling link =
echo "== H. lifecycle.sh and a broken .hive =="
H1="$(mk_proj "$home_root/h1")"; printf 'keep\n' > "$H1/.hive"
run "$H1" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$H1"
verdict "H1 real, .hive is a regular file: exit 0, no events file" 0 yes no "$H1/.hive/events.jsonl"
[ "$(cat "$H1/.hive")" = keep ] && ok "H1b .hive file content unchanged" || bad "H1b .hive file was modified"

H2="$(mk_proj "$work/h2")"; printf 'keep\n' > "$H2/.hive"
run "$H2" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$H2"
verdict "H2 scratch, .hive is a regular file: exit 0, no attempt" 0 no no "$H2/.hive/events.jsonl"

if [ -n "$RO" ]; then
  H3="$(mk_proj "$home_root/h3")"; mkdir "$H3/.hive"; chmod 555 "$H3/.hive"
  run "$H3" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$H3"
  verdict "H3 real, .hive read-only dir: exit 0, nothing written" 0 yes no "$H3/.hive/events.jsonl"
  [ -z "$(ls -A "$H3/.hive")" ] && ok "H3b read-only .hive still empty" || bad "H3b read-only .hive got files"
  chmod 755 "$H3/.hive"
else skip "H3 read-only .hive $NO_RO"; fi

if [ -n "$LINKS" ]; then   # where there is no /dev/full (macOS) the link dangles, and opening it fails
H4="$(mk_proj "$home_root/h4")"; mkdir -p "$H4/.hive"; ln -s /dev/full "$H4/.hive/events.jsonl"
run "$H4" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$H4"
verdict "H4 real, events.jsonl -> /dev/full: exit 0" 0 yes no "$H4/.hive/events.jsonl"
else skip "H4 events.jsonl -> /dev/full $NO_LINKS"; fi

H5="$(mk_proj "$home_root/h5")"; mkdir -p "$H5/.hive/events.jsonl"
run "$H5" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$H5"
verdict "H5 real, events.jsonl is a directory: exit 0" 0 yes no "$H5/.hive/events.jsonl"

if [ -n "$LINKS" ]; then
H6="$(mk_proj "$home_root/h6")"; ln -s "$work/h6-dangle-target" "$H6/.hive"
run "$H6" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$H6"
if [ "$RC" = 0 ] && [ ! -e "$work/h6-dangle-target" ]; then ok "H6 .hive is a dangling symlink: exit 0, target not created"
else bad "H6 dangling .hive: rc=$RC, target exists=$([ -e "$work/h6-dangle-target" ] && echo yes || echo no)"; fi
else skip "H6 dangling .hive symlink $NO_LINKS"; fi

if [ -n "$FSIZE" ]; then
# H7: the disk is full. The Python-set limit (T11_FSIZE=512) makes writes past 512 bytes fail; the
# event line is ~900 bytes. Written inline, three fresh projects; every run must be clean.
BIGSRC="$(printf 'a%.0s' $(seq 800))"
h7_bad=""
for i in 1 2 3; do
  H7="$(mk_proj "$home_root/h7-$i")"
  ( cd "$H7" && printf '%s' '{"hook_event_name":"SessionStart","session_id":"t11-h7","source":"'"$BIGSRC"'"}' \
      | env -i PATH="$stub:$PATH" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT=9 CLAUDE_PROJECT_DIR="$H7" T11_FSIZE=512 "$PY" -c "$RLIMIT_PY" bash "$here/lifecycle.sh" ) >/dev/null 2>&1
  rc=$?
  if [ "$rc" != 0 ] || ! lines_valid "$H7/.hive/events.jsonl"; then h7_bad="$h7_bad run$i(rc=$rc,bytes=$(wc -c < "$H7/.hive/events.jsonl" 2>/dev/null | tr -d ' '))"; fi
done
if [ -z "$h7_bad" ]; then ok "H7 disk full mid-write, 3 runs: exit 0, no partial JSON line left"
else bad "H7 disk full mid-write:$h7_bad (want exit 0 and no partial line)"; fi
H7="$home_root/h7-1"

# H8: after a full-disk run, the next normal event must not be glued onto a partial line.
run "$H7" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$H7"
if lines_valid "$H7/.hive/events.jsonl" && [ "$(wc -l < "$H7/.hive/events.jsonl" | tr -d ' ')" -ge 1 ]; then ok "H8 event after a full-disk run is a clean line"
else bad "H8 next event was glued onto the partial line from H7"; fi
rm -rf "$H7/.hive"
else skip "H7/H8 disk full mid-write $NO_FSIZE"; fi

# ==== G. gate.sh with a broken .hive, and a full disk ========================
echo "== G. gate.sh and a broken .hive =="
G1="$(mk_gate "$home_root/g1" "$GATE_TOML")"; printf 'keep\n' > "$G1/.hive"
run "$G1" gate.sh "$(STOP_JSON t11-g1)" CLAUDE_PROJECT_DIR="$G1"
verdict "G1 real gate, failing, .hive is a file: blocks with exit 2, no events file" 2 yes no "$G1/.hive/events.jsonl"
[ "$(cat "$G1/.hive")" = keep ] && ok "G1b .hive file content unchanged" || bad "G1b .hive file was modified"

if [ -n "$RO" ]; then
  G2="$(mk_gate "$home_root/g2" "$GATE_TOML")"; mkdir "$G2/.hive"; chmod 555 "$G2/.hive"
  run "$G2" gate.sh "$(STOP_JSON t11-g2)" CLAUDE_PROJECT_DIR="$G2"
  verdict "G2 real gate, failing, .hive read-only: blocks with exit 2, nothing written" 2 yes no "$G2/.hive/events.jsonl"
  chmod 755 "$G2/.hive"
else skip "G2 read-only .hive $NO_RO"; fi

G3="$(mk_gate "$home_root/g3" $'[project]\nname = "t11-hostile"\non_stop = "true"\n')"; printf 'keep\n' > "$G3/.hive"
run "$G3" gate.sh "$(STOP_JSON t11-g3)" CLAUDE_PROJECT_DIR="$G3"
verdict "G3 real gate, passing, .hive is a file: exit 0" 0 yes no "$G3/.hive/events.jsonl"

if [ -n "$FSIZE" ]; then
# G4: gate.run line is long (long project name and branch), and the disk fills mid-write.
# Same full-disk limit as H7. Each run has its own session id because the retry counter persists.
LONGNAME="$(printf 'n%.0s' $(seq 150))"
g4_bad=""
for i in 1 2 3; do
  G4="$(mk_gate "$home_root/g4-$i" "$(printf '[project]\nname = "%s"\non_stop = "false"\nmax_stop_retries = 1\n' "$LONGNAME")")"
  ( cd "$G4" && git symbolic-ref HEAD "refs/heads/$(printf 'b%.0s' $(seq 200))" )
  ( cd "$G4" && printf '%s' "$(STOP_JSON "t11-g4-$i")" \
      | env -i PATH="$stub:$PATH" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT=9 CLAUDE_PROJECT_DIR="$G4" T11_FSIZE=512 "$PY" -c "$RLIMIT_PY" bash "$here/gate.sh" ) >/dev/null 2>&1
  rc=$?
  if [ "$rc" != 2 ] || ! lines_valid "$G4/.hive/events.jsonl"; then g4_bad="$g4_bad run$i(rc=$rc)"; fi
done
if [ -z "$g4_bad" ]; then ok "G4 disk full during gate.run write, 3 runs: still blocks (exit 2), no partial line"
else bad "G4 disk full during gate.run:$g4_bad (want exit 2 and no partial line)"; fi
else skip "G4 disk full during gate.run $NO_FSIZE"; fi

# ==== PE. post-edit.sh: never posts, never touches .hive ======================
echo "== PE. post-edit.sh =="
PE1="$(mk_proj "$home_root/pe1")"; printf 'on_edit = "true"\n' >> "$PE1/hive.toml"; printf 'keep\n' > "$PE1/.hive"
run "$PE1" post-edit.sh '{}' CLAUDE_PROJECT_DIR="$PE1"
verdict "PE1 real, on_edit passes, .hive is a file: exit 0, no attempt" 0 no no "$PE1/.hive/events.jsonl"
if [ -n "$RO" ]; then
  PE2="$(mk_proj "$home_root/pe2")"; printf 'on_edit = "false"\n' >> "$PE2/hive.toml"; mkdir "$PE2/.hive"; chmod 555 "$PE2/.hive"
  run "$PE2" post-edit.sh '{}' CLAUDE_PROJECT_DIR="$PE2"
  verdict "PE2 real, on_edit fails, .hive read-only: exit 2 (send to Claude), no attempt" 2 no no "$PE2/.hive/events.jsonl"
  chmod 755 "$PE2/.hive"
else skip "PE2 read-only .hive $NO_RO"; fi

# ==== S. session and agent ids; gate counter paths ============================
echo "== S. session ids and counter paths =="
S_SCR="$(mk_proj "$work/s-scratch")"
SID200="$(printf 'a%.0s' $(seq 200))"
run "$S_SCR" lifecycle.sh '{"hook_event_name":"SessionStart","session_id":"'"$SID200"'"}' CLAUDE_PROJECT_DIR="$S_SCR"
if [ "$RC" = 0 ] && [ "$(jq -r '.session | length' "$S_SCR/.hive/events.jsonl" 2>/dev/null)" = 200 ]; then ok "S1 200-char session_id: kept whole, valid line"
else bad "S1 200-char session_id: rc=$RC, session length=$(jq -r '.session | length' "$S_SCR/.hive/events.jsonl" 2>/dev/null)"; fi
rm -rf "$S_SCR/.hive"

if [ -n "$LOCALE_UTF8" ]; then
  SID_E="$(pysid '"a"*199 + "\u00e9"')"   # 199 ASCII + one 2-byte character: 200 characters, 201 bytes
  LOCALE="$LOCALE_UTF8" run "$S_SCR" lifecycle.sh '{"hook_event_name":"SessionStart","session_id":"'"$SID_E"'"}' CLAUDE_PROJECT_DIR="$S_SCR"
  if [ "$RC" = 0 ] && lines_valid "$S_SCR/.hive/events.jsonl" && [ "$(jq -r '.session | length' "$S_SCR/.hive/events.jsonl")" = 200 ]; then
    ok "S2 session 200 characters with a 2-byte character: valid line, 200 characters kept"
  else bad "S2 multibyte session at the cut: rc=$RC, valid=$(lines_valid "$S_SCR/.hive/events.jsonl" && echo yes || echo no)"; fi
  rm -rf "$S_SCR/.hive"

  SID_EMO="$(pysid '"\U0001F600"*250')"   # 250 emoji, 1000 bytes
  LOCALE="$LOCALE_UTF8" run "$S_SCR" lifecycle.sh '{"hook_event_name":"SessionStart","session_id":"'"$SID_EMO"'"}' CLAUDE_PROJECT_DIR="$S_SCR"
  if [ "$RC" = 0 ] && lines_valid "$S_SCR/.hive/events.jsonl" && [ "$(jq -r '.session | length' "$S_SCR/.hive/events.jsonl")" = 200 ]; then
    ok "S3 250 emoji session_id: capped at 200 characters, valid line"
  else bad "S3 250 emoji session_id: rc=$RC"; fi
  rm -rf "$S_SCR/.hive"
else skip "S2/S3 multibyte session ids (no UTF-8 locale)"; fi

# S4: path-like ids stay inside TMPDIR.
S4T="$work/s4-tmp"; S4P="$(mk_gate "$home_root/s4" "$GATE_TOML")"; mkdir -p "$S4T"
RUN_TMPDIR="$S4T" run "$S4P" gate.sh '{"hook_event_name":"Stop","session_id":"../../t11esc/x y\nz"}' CLAUDE_PROJECT_DIR="$S4P"
if [ "$RC" = 2 ] && [ -z "$(ls -d "$work"/t11esc* 2>/dev/null)" ] \
   && [ "$(find "$S4T" -mindepth 1 -maxdepth 1 ! -name 'hive-gate-*' -exec printf x \; | wc -c | tr -d ' ')" = 0 ] \
   && [ "$(find "$S4T" -mindepth 1 -maxdepth 1 -name 'hive-gate-*' -exec printf x \; | wc -c | tr -d ' ')" = 1 ]; then
  ok "S4 session ../../ / space / newline: counter stays in TMPDIR, nothing escapes"
else bad "S4 path-like session id: rc=$RC, entries in TMPDIR: $(find "$S4T" -mindepth 1 -maxdepth 1 -exec printf x \; | wc -c | tr -d ' ')"; fi

# S5: a 300-char session id is cut to 100 for the counter, and the retry count still works.
S5T="$work/s5-tmp"; S5P="$(mk_gate "$home_root/s5" "$GATE_TOML")"; mkdir -p "$S5T"
S5SID="$(printf 'c%.0s' $(seq 300))"
RUN_TMPDIR="$S5T" run "$S5P" gate.sh "$(STOP_JSON "$S5SID")" CLAUDE_PROJECT_DIR="$S5P"; r1=$RC
RUN_TMPDIR="$S5T" run "$S5P" gate.sh "$(STOP_JSON "$S5SID")" CLAUDE_PROJECT_DIR="$S5P"; r2=$RC
[ "$r1" = 2 ] && [ "$r2" = 0 ] && ok "S5 300-char session: 1st stop blocked, 2nd lets it go (gave up at max=1)" \
  || bad "S5 300-char session: rc1=$r1 (want 2), rc2=$r2 (want 0)"

# S6: 100 emoji session + 100 emoji agent: the counter name is 801 bytes, over NAME_MAX (255).
if [ -n "$LOCALE_UTF8" ]; then
  S6T="$work/s6-tmp"; S6P="$(mk_gate "$home_root/s6" "$GATE_TOML")"; mkdir -p "$S6T"
  EMO100="$(pysid '"\U0001F600"*100')"
  SUB6='{"hook_event_name":"SubagentStop","session_id":"'"$EMO100"'","agent_type":"implementer","agent_id":"'"$EMO100"'"}'
  LOCALE="$LOCALE_UTF8" RUN_TMPDIR="$S6T" run "$S6P" gate.sh "$SUB6" CLAUDE_PROJECT_DIR="$S6P"; r1=$RC
  LOCALE="$LOCALE_UTF8" RUN_TMPDIR="$S6T" run "$S6P" gate.sh "$SUB6" CLAUDE_PROJECT_DIR="$S6P"; r2=$RC
  [ "$r1" = 2 ] && [ "$r2" = 0 ] && ok "S6 emoji session+agent (801-byte counter name): gate gives up at max=1" \
    || bad "S6 emoji session+agent: rc1=$r1, rc2=$r2 (want 2 then 0): counter cannot be saved, so the gate never gives up"
else skip "S6 emoji counter names (no UTF-8 locale)"; fi

# S7: TMPDIR is read-only: the retry counter can't be saved.
if [ -n "$RO" ]; then
  S7T="$work/s7-ro"; S7P="$(mk_gate "$home_root/s7" "$GATE_TOML")"; mkdir -p "$S7T"; chmod 555 "$S7T"
  RUN_TMPDIR="$S7T" run "$S7P" gate.sh "$(STOP_JSON t11-s7)" CLAUDE_PROJECT_DIR="$S7P"; r1=$RC
  RUN_TMPDIR="$S7T" run "$S7P" gate.sh "$(STOP_JSON t11-s7)" CLAUDE_PROJECT_DIR="$S7P"; r2=$RC
  chmod 755 "$S7T"
  [ "$r1" = 2 ] && [ "$r2" = 0 ] && ok "S7 TMPDIR read-only: gate still gives up at max=1" \
    || bad "S7 TMPDIR read-only: rc1=$r1, rc2=$r2 (want 2 then 0): the stop is blocked forever"
else skip "S7 read-only TMPDIR $NO_RO"; fi

# S8: the counter path is already a directory.
S8T="$work/s8-tmp"; S8P="$(mk_gate "$home_root/s8" "$GATE_TOML")"; mkdir -p "$S8T/hive-gate-t11-s8"
RUN_TMPDIR="$S8T" run "$S8P" gate.sh "$(STOP_JSON t11-s8)" CLAUDE_PROJECT_DIR="$S8P"; r1=$RC
RUN_TMPDIR="$S8T" run "$S8P" gate.sh "$(STOP_JSON t11-s8)" CLAUDE_PROJECT_DIR="$S8P"; r2=$RC
[ "$r1" = 2 ] && [ "$r2" = 0 ] && ok "S8 counter path is a directory: gate still gives up at max=1" \
  || bad "S8 counter path is a directory: rc1=$r1, rc2=$r2 (want 2 then 0)"

# S9: a corrupt counter file ("1 2") must not make the gate exit with something other than 2.
S9T="$work/s9-tmp"; S9P="$(mk_gate "$home_root/s9" "$GATE_TOML")"; mkdir -p "$S9T"
printf '1 2' > "$S9T/hive-gate-t11-s9"
RUN_TMPDIR="$S9T" run "$S9P" gate.sh "$(STOP_JSON t11-s9)" CLAUDE_PROJECT_DIR="$S9P"
[ "$RC" = 2 ] && ok "S9 corrupt counter '1 2': gate still blocks (exit 2)" || bad "S9 corrupt counter '1 2': exit $RC (want 2; anything else lets the stop through)"

# S10: a counter file holding an arithmetic subscript with a command substitution.
S10T="$work/s10-tmp"; S10P="$(mk_gate "$home_root/s10" "$GATE_TOML")"; mkdir -p "$S10T"
printf '%s' "a[\$(touch $work/t11-pwn10)]" > "$S10T/hive-gate-t11-s10"
RUN_TMPDIR="$S10T" run "$S10P" gate.sh "$(STOP_JSON t11-s10)" CLAUDE_PROJECT_DIR="$S10P"
[ ! -e "$work/t11-pwn10" ] && ok "S10 counter file with \$(...) in it: not executed" \
  || bad "S10 counter file is evaluated as arithmetic: command substitution ran (exit $RC)"

# S11: hook_event_name is used in a file name without checks.
S11P="$(mk_gate "$home_root/s11" "$GATE_TOML")"
run "$S11P" gate.sh '{"hook_event_name":"../../t11-evil","session_id":"t11-s11"}' CLAUDE_PROJECT_DIR="$S11P"
[ ! -e "$S11P/t11-evil.json" ] && ok "S11 hook_event_name '../../t11-evil': no file written outside .git/hive-hooks" \
  || bad "S11 hook_event_name '../../t11-evil' wrote $S11P/t11-evil.json (outside .git/hive-hooks)"

# ==== T. hive.toml values the parser may misread ==============================
echo "== T. hive.toml parsing =="
T1="$(mk_gate "$home_root/t1" $'[project]\nname = "t11-hostile"\non_stop = "false" # must still block\nmax_stop_retries = 1\n')"
run "$T1" gate.sh "$(STOP_JSON t11-t1)" CLAUDE_PROJECT_DIR="$T1"
[ "$RC" = 2 ] && ok "T1 on_stop with a trailing comment: gate runs and blocks" \
  || bad "T1 on_stop with a trailing comment: exit $RC (want 2). The gate is silently skipped"

T2="$(mk_gate "$home_root/t2" $'[project]\nname = "t11-hostile"\non_stop = "sh -c \\"exit 1\\""\nmax_stop_retries = 1\n')"
run "$T2" gate.sh "$(STOP_JSON t11-t2)" CLAUDE_PROJECT_DIR="$T2"
[ "$RC" = 2 ] && ok "T2 on_stop with escaped double quotes: gate runs and blocks" \
  || bad "T2 on_stop with escaped double quotes: exit $RC (want 2). The value is cut at the first quote"

T3="$(mk_proj "$home_root/t3")"; printf 'on_edit = "false" # must still fail\n' >> "$T3/hive.toml"
run "$T3" post-edit.sh '{}' CLAUDE_PROJECT_DIR="$T3"
[ "$RC" = 2 ] && ok "T3 on_edit with a trailing comment: check runs, exit 2" \
  || bad "T3 on_edit with a trailing comment: exit $RC (want 2). The check is silently skipped"

T4="$(mk_gate "$home_root/t4" $'[project]\r\nname = "t11-hostile"\r\non_stop = "false"\r\nmax_stop_retries = 1\r\n')"
run "$T4" gate.sh "$(STOP_JSON t11-t4)" CLAUDE_PROJECT_DIR="$T4"
[ "$RC" = 2 ] && ok "T4 hive.toml with CRLF line endings: gate blocks" || bad "T4 CRLF hive.toml: exit $RC (want 2)"

T5="$(mk_gate "$home_root/t5" $'[project]\nname = "t11-hostile"\nmax_stop_retries = 1\non_stop = "false"')"
run "$T5" gate.sh "$(STOP_JSON t11-t5)" CLAUDE_PROJECT_DIR="$T5"
[ "$RC" = 2 ] && ok "T5 hive.toml with no newline at end: gate blocks" || bad "T5 no trailing newline: exit $RC (want 2)"

T6="$(mk_gate "$home_root/t6" $'[project]\nname = "t11-hostile"\n   on_stop = "false"\nmax_stop_retries = 1\n')"
run "$T6" gate.sh "$(STOP_JSON t11-t6)" CLAUDE_PROJECT_DIR="$T6"
[ "$RC" = 2 ] && ok "T6 indented on_stop: gate blocks" || bad "T6 indented on_stop: exit $RC (want 2)"

# ==== X. huge input ============================================================
echo "== X. huge input =="
X1="$(mk_proj "$home_root/x1")"
BIG600="$(printf 'z%.0s' $(seq 600000))"
run "$X1" lifecycle.sh '{"hook_event_name":"SessionStart","session_id":"t11-x1","source":"'"$BIG600"'"}' CLAUDE_PROJECT_DIR="$X1"
if [ "$RC" = 0 ] && { [ -s "$CURL_LOG" ] || grep -q session.start "$X1/.hive/events.jsonl" 2>/dev/null; }; then
  ok "X1 600 KB 'source' field: exit 0, event attempted or written"
else bad "X1 600 KB 'source' field: rc=$RC, event lost (argv too long for jq --arg?)"
fi

X2_SID="$(pysid '"s"*1000000')"
X2P="$(mk_gate "$home_root/x2" "$GATE_TOML")"; X2T="$work/x2-tmp"; mkdir -p "$X2T"
RUN_TMPDIR="$X2T" run "$X2P" gate.sh "$(STOP_JSON "$X2_SID")" CLAUDE_PROJECT_DIR="$X2P"
[ "$RC" = 2 ] && ok "X2 1 MB session_id on a failing gate: blocks (exit 2)" || bad "X2 1 MB session_id: exit $RC (want 2)"

# ==== C. concurrency ===========================================================
echo "== C. concurrency =="
C1P="$(mk_gate "$home_root/c1" "$(printf '[project]\nname = "t11-hostile"\non_stop = "false"\nmax_stop_retries = 3\n')")"
C1T="$work/c1-tmp"; mkdir -p "$C1T"
for i in $(seq 20); do
  ( RUN_TMPDIR="$C1T" run "$C1P" gate.sh "$(STOP_JSON t11-c1)" CLAUDE_PROJECT_DIR="$C1P"; echo "$RC" > "$work/c1-$i.rc" ) &
done
wait
c1_bad=""; for i in $(seq 20); do rc="$(cat "$work/c1-$i.rc" 2>/dev/null)"; case "$rc" in 0|2) ;; *) c1_bad="$c1_bad $rc";; esac; done
[ -z "$c1_bad" ] && ok "C1 20 parallel failing gates (same session): every exit is 0 or 2" \
  || bad "C1 parallel gates produced exit codes:$c1_bad"

if [ -n "$RO" ]; then
  C2="$(mk_proj "$home_root/c2")"; mkdir "$C2/.hive"; chmod 555 "$C2/.hive"
  for i in $(seq 20); do ( run "$C2" lifecycle.sh "$START" CLAUDE_PROJECT_DIR="$C2"; echo "$RC" > "$work/c2-$i.rc" ) & done
  wait
  c2_bad=""; for i in $(seq 20); do [ "$(cat "$work/c2-$i.rc" 2>/dev/null)" = 0 ] || c2_bad="$c2_bad $i"; done
  [ -z "$c2_bad" ] && ok "C2 20 parallel lifecycle runs, .hive read-only: all exit 0" || bad "C2 parallel read-only .hive: non-zero exits for runs:$c2_bad"
  chmod 755 "$C2/.hive"
else skip "C2 parallel read-only .hive $NO_RO"; fi

echo "---"
echo "passed: $pass  failed: $fail  skipped: $skipped"
[ "$fail" = 0 ]
