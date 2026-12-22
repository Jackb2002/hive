#!/usr/bin/env bash
# T14 edge cases for the pause switch: scripts/pause.sh, scripts/gate.sh and scripts/lib.sh.
# Everything runs in scratch projects under mktemp (scratch paths, HIVE_DEFAULT_PORT="" on every
# call), so nothing is POSTed to hived and nothing touches ~/.hive or port 7473.
# Each check prints PASS or FAIL. A FAIL is a finding. Run: bash scripts/test-pause-edges.sh
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"
pass=0; fail=0; skipped=0
ok()  { echo "PASS: $1"; pass=$((pass + 1)); }
bad() { echo "FAIL: $1"; fail=$((fail + 1)); }
skip() { echo "SKIP: $1"; skipped=$((skipped + 1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1 [$2]"; fi; }

work="$(mktemp -d)"
trap 'chmod -R u+w "$work" 2>/dev/null; rm -rf "$work"' EXIT
mkdir -p "$work/tmp"

stop='{"hook_event_name":"Stop","session_id":"s-edge"}'
sub_impl='{"hook_event_name":"SubagentStop","session_id":"s-edge","agent_id":"a1","agent_type":"hive:implementer"}'
sub_rev='{"hook_event_name":"SubagentStop","session_id":"s-edge","agent_id":"a2","agent_type":"hive:reviewer"}'

# xrun <project dir> <cmd...>: the command with a clean environment, the hook's view of the project.
xrun() { local dir="$1"; shift; env -i PATH="$PATH" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT="" CLAUDE_PROJECT_DIR="$dir" "$@"; }
# gate <project dir> <hook json>: sets rc and err (the gate's stderr).
gate() { err="$(printf '%s' "$2" | xrun "$1" bash "$here/gate.sh" 2>&1 >/dev/null)"; rc=$?; }
# pausecmd <project dir> <pause.sh args...>: sets out, prc.
pausecmd() { local dir="$1"; shift; out="$(xrun "$dir" bash "$here/pause.sh" "$@" 2>&1)"; prc=$?; }
# newproj <dir> [nogit]: a scratch project whose on_stop always fails, with a dirty tree.
newproj() {
  local d="$1"
  mkdir -p "$d/.hive"
  printf '[project]\nname = "edge"\n\n[checks]\non_stop = "touch ran-on-stop; exit 1"\nmax_stop_retries = 3\n' > "$d/hive.toml"
  # git from inside the folder: Git Bash doesn't convert an argument holding a quote for git.exe.
  [ "${2:-}" = nogit ] || (cd "$d" && git init -q)
  echo dirty > "$d/file.txt"
}
# count_kind <project dir> <kind>: how many events of that kind went to the events file.
count_kind() { local n; n="$(grep -c "\"kind\":\"$2\"" "$1/.hive/events.jsonl" 2>/dev/null)"; echo "${n:-0}"; }

# ---- 1. Marker shapes: whatever is in the marker, the gate reads "paused" ----
p="$work/shapes"; newproj "$p"
mkdir -p "$p/.git/hive-paused"
gate "$p" "$stop"
check "a directory named hive-paused still reads as paused to the gate (rc 0)" '[ "$rc" = 0 ] && [[ "$err" == *"hive gate: paused"* ]]'
check "a directory marker: /hive:resume removes it and exits 0" 'pausecmd "$p" resume && [ "$prc" = 0 ] && [ ! -e "$p/.git/hive-paused" ]'
gate "$p" "$stop"
check "after resuming a directory marker the gate runs on_stop again (rc 2)" '[ "$rc" = 2 ]'

p="$work/garbage"; newproj "$p"
printf 'garbage {{{ not json\n' > "$p/.git/hive-paused"
gate "$p" "$stop"
check "garbage JSON marker reads as paused (rc 0)" '[ "$rc" = 0 ] && [[ "$err" == *"hive gate: paused"* ]]'
pausecmd "$p" status
check "status of a garbage marker says paused" '[[ "$out" == paused:* ]]'

p="$work/empty"; newproj "$p"
: > "$p/.git/hive-paused"
gate "$p" "$stop"
check "an empty (0-byte) marker reads as paused (rc 0)" '[ "$rc" = 0 ] && [[ "$err" == *"hive gate: paused"* ]]'

if can_unreadable; then
p="$work/unreadable"; newproj "$p"
printf '{"since":"2026-12-21T10:00:00Z","by":"skill"}\n' > "$p/.git/hive-paused"; chmod 000 "$p/.git/hive-paused"
gate "$p" "$stop"
check "an unreadable marker (mode 000) still reads as paused (rc 0)" '[ "$rc" = 0 ] && [[ "$err" == *"hive gate: paused"* ]]'
chmod 600 "$p/.git/hive-paused"
else skip "an unreadable marker (mode 000): chmod doesn't stop reads here (Windows, or running as root)"; fi

p="$work/bigmarker"; newproj "$p"
head -c 5000000 /dev/zero | tr '\0' 'x' > "$p/.git/hive-paused"
gate "$p" "$stop"
check "a 5 MB marker reads as paused (rc 0)" '[ "$rc" = 0 ]'

# ---- 2. Idempotence and event counts ----
p="$work/idem"; newproj "$p"
pausecmd "$p" resume
check "resume when not paused says so and exits 0" '[ "$prc" = 0 ] && [[ "$out" == "was not paused" ]]'
check "resume when not paused sends no project.resumed event" '[ "$(count_kind "$p" project.resumed)" = 0 ]'
pausecmd "$p" pause skill
check "first pause says paused" '[ "$prc" = 0 ] && [[ "$out" == paused\ since* ]]'
first="$(cat "$p/.git/hive-paused")"
pausecmd "$p" pause other
check "second pause says already paused and exits 0" '[ "$prc" = 0 ] && [[ "$out" == "already paused"* ]]'
check "second pause keeps the first marker byte for byte" '[ "$(cat "$p/.git/hive-paused")" = "$first" ]'
check "two pauses send exactly one project.paused event" '[ "$(count_kind "$p" project.paused)" = 1 ]'
pausecmd "$p" resume
pausecmd "$p" pause
pausecmd "$p" resume
check "pause, resume, pause, resume sends two paused and two resumed events" \
  '[ "$(count_kind "$p" project.paused)" = 2 ] && [ "$(count_kind "$p" project.resumed)" = 2 ]'
pausecmd "$p" status
check "status of a running project says not paused" '[ "$out" = "not paused" ]'

# ---- 3. Bad input to pause.sh ----
p="$work/args"; newproj "$p"
pausecmd "$p" bogus
check "an unknown subcommand exits 2 and writes no marker" '[ "$prc" = 2 ] && [ ! -e "$p/.git/hive-paused" ]'

hostile="$work/args/PWNED"
pausecmd "$p" pause '$(touch '"$hostile"')' '"; touch '"$hostile"'; "'
check "a hostile 'by' argument runs no command" '[ ! -e "$hostile" ] && [ ! -e "$p/PWNED" ]'
check "a hostile 'by' still gives valid marker JSON" 'jq -e . "$p/.git/hive-paused" >/dev/null'
check "a hostile 'by' is sanitised to safe characters" \
  'jq -r .by "$p/.git/hive-paused" | grep -qx "[A-Za-z0-9._ -]*"'
check "a hostile 'by' gives a valid events line" \
  'jq -e -s "all(.[]; .kind | type == \"string\")" "$p/.hive/events.jsonl" >/dev/null'
pausecmd "$p" resume

p="$work/longby"; newproj "$p"
long="$(head -c 10000 /dev/zero | tr '\0' 'b')"
pausecmd "$p" pause "$long"
check "a 10000-byte 'by' is cut to 40 bytes in the marker" '[ "$(jq -j .by "$p/.git/hive-paused" | wc -c)" -le 40 ]'
pausecmd "$p" resume

# ---- 4. Project roots that are odd or not git ----
p="$work/nogit"; newproj "$p" nogit
pausecmd "$p" pause
check "pause in a folder with no git exits 1 and says why" '[ "$prc" = 1 ] && [[ "$out" == *"not a git project"* ]]'
check "pause in a folder with no git writes no event" '[ "$(count_kind "$p" project.paused)" = 0 ]'
pausecmd "$p" status
check "status in a folder with no git exits 1" '[ "$prc" = 1 ]'
gate "$p" "$stop"
check "gate in a folder with no git lets the stop through (rc 0) and runs no on_stop" \
  '[ "$rc" = 0 ] && [ ! -e "$p/ran-on-stop" ]'

p="$work/nohive"; mkdir -p "$p"; git -C "$p" init -q; echo dirty > "$p/f"
pausecmd "$p" pause
check "pause without a hive.toml exits 1 and writes no marker" '[ "$prc" = 1 ] && [ ! -e "$p/.git/hive-paused" ]'

p="$work/spaces ' \$x ü"; newproj "$p"
pausecmd "$p" pause skill
check "a root with spaces, quotes, a dollar sign and unicode: pause works" '[ "$prc" = 0 ] && [ -f "$p/.git/hive-paused" ]'
gate "$p" "$stop"
check "a root with spaces, quotes, a dollar sign and unicode: gate skips (rc 0)" '[ "$rc" = 0 ] && [ ! -e "$p/ran-on-stop" ]'
pausecmd "$p" resume
gate "$p" "$stop"
check "a root with spaces, quotes, a dollar sign and unicode: resumed gate runs on_stop (rc 2)" '[ "$rc" = 2 ]'

# ---- 5. Linked worktrees share one marker ----
p="$work/wtmain"; newproj "$p"
git -C "$p" add hive.toml && git -C "$p" -c user.email=t@t -c user.name=t commit -q -m init
git -C "$p" worktree add -q "$work/wtlinked" -b wtedge 2>/dev/null
wt="$work/wtlinked"; echo dirty > "$wt/other.txt"
pausecmd "$wt" pause wt
check "pause from a linked worktree exits 0" '[ "$prc" = 0 ]'
check "the marker is in the main checkout's git dir, not the worktree's" '[ -f "$p/.git/hive-paused" ] && [ ! -e "$p/.git/worktrees/wtlinked/hive-paused" ]'
pausecmd "$p" status
check "the main checkout sees the worktree's pause" '[[ "$out" == paused:* ]]'
gate "$p" "$stop"
check "the main checkout's gate skips while the worktree pause holds (rc 0)" '[ "$rc" = 0 ]'
pausecmd "$p" pause main
check "pausing from the main checkout while paused says already paused" '[[ "$out" == "already paused"* ]]'
pausecmd "$p" resume
check "resume from the main checkout clears the worktree's view too" \
  'pausecmd "$wt" status && [[ "$out" == "not paused" ]]'
gate "$wt" "$stop"
check "the worktree's gate runs on_stop again after the main checkout resumed (rc 2)" '[ "$rc" = 2 ]'

# ---- 6. Gate input: huge, empty, garbage, and subagents while paused ----
p="$work/input"; newproj "$p"
pausecmd "$p" pause
gate "$p" ""
check "paused gate with empty stdin exits 0" '[ "$rc" = 0 ]'
gate "$p" "not json at all {{"
check "paused gate with garbage stdin exits 0" '[ "$rc" = 0 ]'
huge_id="$(head -c 1000000 /dev/zero | tr '\0' 'a')"
gate "$p" "{\"hook_event_name\":\"Stop\",\"session_id\":\"$huge_id\"}"
check "paused gate with a 1 MB session_id exits 0" '[ "$rc" = 0 ]'
gate "$p" "$sub_impl"
check "paused SubagentStop (implementer) exits 0 and sends agent.stop" '[ "$rc" = 0 ] && [ "$(count_kind "$p" agent.stop)" -ge 1 ]'
gate "$p" "$sub_rev"
check "paused SubagentStop (reviewer) exits 0" '[ "$rc" = 0 ]'
gate "$p" '{"hook_event_name":"SubagentStop","session_id":"s-edge"}'
check "paused SubagentStop with no agent_type exits 0" '[ "$rc" = 0 ]'
check "paused gate never ran on_stop" '[ ! -e "$p/ran-on-stop" ]'
pausecmd "$p" resume

# ---- 7. Gate without jq: the pause check doesn't need it ----
# A PATH with no jq on it: first the folders that hold none; where jq shares a folder with the
# tools the gate needs (/usr/bin), a folder of links to everything but jq.
usable() { env -i PATH="$1" HOME="$HOME" "$BASH" -c '! command -v jq && command -v git && command -v dirname && command -v cat && command -v env' >/dev/null 2>&1; }
nojq=""; IFS=: read -r -a path_dirs <<< "$PATH"
for d in "${path_dirs[@]}"; do
  [ -n "$d" ] && [ ! -e "$d/jq" ] && [ ! -e "$d/jq.exe" ] && nojq="${nojq:+$nojq:}$d"
done
if ! usable "$nojq" && can_symlink; then
  nojq="$work/nojq"; mkdir -p "$nojq"
  for d in "${path_dirs[@]}" /usr/bin /bin; do
    for f in "$d"/*; do
      n="$(basename "$f")"; [ "$n" = jq ] && continue
      [ -e "$nojq/$n" ] || ln -s "$f" "$nojq/$n" 2>/dev/null
    done
  done
fi
if usable "$nojq"; then
  p="$work/nojqproj"; newproj "$p"
  pausecmd "$p" pause
  err="$(printf '%s' "$stop" | env -i PATH="$nojq" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT="" CLAUDE_PROJECT_DIR="$p" "$BASH" "$here/gate.sh" 2>&1 >/dev/null)"; rc=$?
  check "without jq, a paused Stop still exits 0 and says why" '[ "$rc" = 0 ] && [[ "$err" == *"hive gate: paused"* ]]'
  check "without jq, the paused Stop does not run on_stop" '[ ! -e "$p/ran-on-stop" ]'
else
  skip "the paused gate without jq: can't build a PATH with git and the shell tools but no jq"
fi

# ---- 8. Concurrency: parallel pause and resume ----
p="$work/race"; newproj "$p"
bad_rounds=0
for round in 1 2 3 4 5; do
  pausecmd "$p" resume >/dev/null
  before="$(count_kind "$p" project.paused)"
  for i in $(seq 1 12); do pausecmd "$p" pause "c$i" >/dev/null & done
  wait
  [ "$(( $(count_kind "$p" project.paused) - before ))" = 1 ] || bad_rounds=$((bad_rounds + 1))
done
check "12 parallel pauses, 5 rounds: each round sends exactly one project.paused (bad rounds: $bad_rounds)" \
  '[ "$bad_rounds" = 0 ]'
pausecmd "$p" resume >/dev/null
pausecmd "$p" pause >/dev/null
before="$(count_kind "$p" project.resumed)"
for i in $(seq 1 12); do pausecmd "$p" resume >/dev/null & done
wait
check "12 parallel resumes of one paused project send exactly one project.resumed" \
  '[ "$(( $(count_kind "$p" project.resumed) - before ))" = 1 ]'

# ---- 9. Write errors and odd marker paths ----
if can_readonly; then
p="$work/ro"; newproj "$p"
chmod 500 "$p/.git"
pausecmd "$p" pause
check "pause into a read-only git dir exits non-zero" '[ "$prc" != 0 ]'
check "a failed pause sends no project.paused event" '[ "$(count_kind "$p" project.paused)" = 0 ]'
chmod 755 "$p/.git"
else skip "pause into a read-only git dir: chmod doesn't stop writes here (Windows, or running as root)"; fi

if can_symlink; then
p="$work/symlink"; newproj "$p"
target="$work/outside-target"
ln -s "$target" "$p/.git/hive-paused"
pausecmd "$p" pause
check "a dangling symlink marker does not make the pause write outside the git dir" '[ ! -e "$target" ]'
rm -f "$p/.git/hive-paused"
else skip "a dangling symlink marker: this system can't make symlinks"; fi

p="$work/gitdirenv"; newproj "$p"
other="$work/otherrepo"; newproj "$other"
out="$(env -i PATH="$PATH" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT="" GIT_DIR="$other/.git" CLAUDE_PROJECT_DIR="$p" bash "$here/pause.sh" pause 2>&1)"; prc=$?
check "with GIT_DIR set in the environment the marker stays in the project's own git dir" \
  '[ -f "$p/.git/hive-paused" ]'

echo "---- $pass passed, $fail failed, $skipped skipped"
[ "$fail" = 0 ]
