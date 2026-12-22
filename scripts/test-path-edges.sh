#!/usr/bin/env bash
# Edge cases for the path and session helpers: hive_git (scripts/lib.sh) with odd folder names,
# hive_paused_file with a caller's GIT_DIR and worktrees, hive_is_scratch with Windows spellings,
# the session_id that hive_event takes from jq (CRLF, huge, odd), and the helpers in testlib.sh.
# Everything runs in mktemp folders with HIVE_PORT set to a closed port, so nothing is POSTed to
# hived and nothing touches ~/.hive or port 7473. Each check prints PASS, FAIL or SKIP with the
# reason. A FAIL is a finding. Run: bash scripts/test-path-edges.sh
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib.sh"
pass=0; fail=0; skipped=0
ok()  { echo "PASS: $1"; pass=$((pass + 1)); }
bad() { echo "FAIL: $1"; fail=$((fail + 1)); }
skip() { echo "SKIP: $1"; skipped=$((skipped + 1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1 [$2]"; fi; }

work="$(mktemp -d)"
near=""
cleanup() { chmod -R u+w "$work" 2>/dev/null; rm -rf "$work"; [ -n "$near" ] && rm -rf "$near"; }
trap cleanup EXIT
export HIVE_PORT=1   # a closed port: an event that is posted fails and goes to the file instead
CLAUDE_PROJECT_DIR="$work" source "$here/lib.sh"; source "$here/events.sh"

# Loads the helpers as a hook would: PROJECT_DIR from CLAUDE_PROJECT_DIR (set per call below).
load() { CLAUDE_PROJECT_DIR="$1" source "$here/lib.sh"; source "$here/events.sh"; PROJECT_DIR="$1"; HIVE_TOML="$1/hive.toml"; }

# same_dir <a> <b>: both name one existing folder, however each is spelled (Git Bash has two names
# for the temp folder, /tmp and /c/.../Temp, and `pwd -P` can answer with either).
same_dir() { [ -d "$1" ] && [ "$1" -ef "$2" ]; }
# same_file <a> <b>: the same name in the same folder; the file itself need not exist.
same_file() { [ "${1##*/}" = "${2##*/}" ] && same_dir "${1%/*}" "${2%/*}"; }

newrepo() {
  mkdir -p "$1" && git -C "$1" init -q && git -C "$1" -c user.name=t -c user.email=t@t commit -q --allow-empty -m x
}

# ---- hive_git with odd folder names ----------------------------------------------------------
names=("plain" "with space" "it's" "[brackets]" "star*" "dollar\$x" "pct%" "semi;colon" "amp&" "ünïcode" "back\\slash" "tab	here")
for n in "${names[@]}"; do
  d="$work/odd/$n"
  if [ ! -d "$work/odd" ]; then mkdir -p "$work/odd"; fi
  if ! newrepo "$d" 2>/dev/null; then skip "hive_git in a folder named '$n': this system can't make that name"; continue; fi
  PROJECT_DIR="$d"
  top="$(hive_git rev-parse --show-toplevel 2>/dev/null)"
  if same_dir "$top" "$d"; then ok "hive_git finds the repository in a folder named '$n'"
  else bad "hive_git finds the repository in a folder named '$n' (got '$top')"; fi
done

d="$work/dirty"; newrepo "$d"; PROJECT_DIR="$d"
echo x > "$d/new file.txt"
check "hive_git status sees an untracked file in a folder with a space" \
  '[ -n "$(hive_git status --porcelain -- . 2>/dev/null)" ]'

# A caller's GIT_DIR and GIT_WORK_TREE must not change which repository hive_git asks.
a="$work/alpha"; b="$work/beta"; newrepo "$a"; newrepo "$b"; PROJECT_DIR="$a"
out="$(GIT_DIR="$b/.git" GIT_WORK_TREE="$b" hive_git rev-parse --show-toplevel 2>/dev/null)"
check "hive_git ignores a caller's GIT_DIR and GIT_WORK_TREE (this folder's repo, not the other)" \
  'same_dir "$out" "$a"'

# A folder that isn't there: no git output and a failure, never git run in the current folder.
PROJECT_DIR="$work/no-such-folder"
out="$(cd "$a" && hive_git rev-parse --show-toplevel 2>/dev/null)"; rc=$?
check "hive_git with a missing PROJECT_DIR prints nothing and fails" '[ -z "$out" ] && [ "$rc" != 0 ]'

# ---- hive_paused_file -------------------------------------------------------------------------
PROJECT_DIR="$a"
p="$(GIT_DIR="$b/.git" hive_paused_file)"
check "hive_paused_file with a caller's GIT_DIR points at this project's git dir" \
  'same_file "$p" "$a/.git/hive-paused"'

wt="$work/alpha-task"
git -C "$a" -c user.name=t -c user.email=t@t worktree add -q -b task "$wt" 2>/dev/null
if [ -d "$wt" ]; then
  PROJECT_DIR="$wt"; p="$(hive_paused_file)"
  check "hive_paused_file from a worktree is the main checkout's git dir" \
    'same_file "$p" "$a/.git/hive-paused"'
else skip "hive_paused_file from a worktree: git can't add a worktree here"; fi

# ---- hive_is_scratch -----------------------------------------------------------------------------
scr="$work/scratch-project"; mkdir -p "$scr"
check "hive_is_scratch: a folder under the mktemp folder is scratch" 'hive_is_scratch "$scr"'
check "hive_is_scratch: a folder named scratchpad anywhere is scratch" \
  'mkdir -p "$work/x/scratchpad/p" && hive_is_scratch "$work/x/scratchpad/p"'
check "hive_is_scratch: a missing folder under HOME with a scratchpad-notes part is not scratch" \
  '! hive_is_scratch "$HOME/hive-spell-missing-$$/scratchpad-notes/p"'
check "hive_is_scratch: a missing folder under HOME with a scratchpad part is scratch" \
  'hive_is_scratch "$HOME/hive-spell-missing-$$/scratchpad/p"'
check "hive_is_scratch: a folder that was deleted under the temp folder is still scratch (posix form)" \
  'hive_is_scratch "$work/deleted/gone/deep"'

if command -v cygpath >/dev/null 2>&1; then
  w="$(cygpath -w "$scr")"; m="$(cygpath -m "$scr")"
  check "hive_is_scratch: the Windows form with backslashes (C:\\...) is scratch" 'hive_is_scratch "$w"'
  check "hive_is_scratch: the Windows form with forward slashes (C:/...) is scratch" 'hive_is_scratch "$m"'
  check "hive_is_scratch: an upper-cased Windows form is scratch" \
    'hive_is_scratch "$(printf %s "$m" | tr a-z A-Z)"'
  check "hive_is_scratch: a lower-cased Windows form is scratch" \
    'hive_is_scratch "$(printf %s "$m" | tr A-Z a-z)"'
  check "hive_is_scratch: the /c/... form is scratch" 'hive_is_scratch "$scr"'
  dm="$(cygpath -m "$work")/deleted/gone/deep"
  check "hive_is_scratch: a deleted folder given as C:/... is scratch" 'hive_is_scratch "$dm"'
  dw="$(cygpath -w "$work")\\deleted\\gone\\deep"
  check "hive_is_scratch: a deleted folder given as C:\\... (backslashes) is scratch" 'hive_is_scratch "$dw"'
else
  skip "Windows spellings of hive_is_scratch: not Git Bash (no cygpath)"
fi

# A near miss of the temp folder (Temp2 beside Temp, or tmp2 beside tmp) is not scratch.
base="${TMPDIR:-/tmp}"
if [ -z "${TMPDIR:-}" ] && command -v cygpath >/dev/null 2>&1; then base="$(cygpath -u "${TEMP:-/tmp}")"; fi
base="${base%/}"
near="$(dirname "$base")/$(basename "$base")2-hive-spell-$$"
if mkdir "$near" 2>/dev/null; then
  check "hive_is_scratch: a near miss of the temp folder ('$(basename "$near")') is not scratch" \
    '! hive_is_scratch "$near/p"'
else
  near=""; skip "near miss of the temp folder: no writable folder beside $base"
fi

# ---- the session_id that hive_event takes from jq -------------------------------------------
proj="$work/sess"; mkdir -p "$proj/.hive"
printf '[project]\nname = "sess-proj"\n' > "$proj/hive.toml"
load "$proj"
ev="$proj/.hive/events.jsonl"

input='{"session_id":"abc-123"}'
hive_event session.start '{}' >/dev/null 2>&1
check "the session_id from jq has no carriage return (CRLF output from Windows jq)" \
  '[ "$(jq -r .session "$ev" 2>/dev/null | tail -n 1)" = "abc-123" ]'
rm -f "$ev"

input='{"session_id":"a\"b\\c"}'
hive_event session.start '{}' >/dev/null 2>&1
check "a session_id with a quote and a backslash is kept as written" \
  '[ "$(tail -n 1 "$ev" | jq -r .session)" = "a\"b\\c" ]'
rm -f "$ev"

long="$(printf 'é%.0s' {1..250})"
input="{\"session_id\":\"$long\"}"
hive_event session.start '{}' >/dev/null 2>&1
check "a 250-character session_id is cut to 200 characters" \
  '[ "$(tail -n 1 "$ev" | jq -r ".session | length")" = "200" ]'
rm -f "$ev"

huge="$(head -c 2000000 /dev/zero | tr '\0' a)"
input="{\"session_id\":\"$huge\"}"
hive_event session.start '{}' >/dev/null 2>&1
check "a 2 MB session_id is cut and the event is still written" \
  '[ "$(tail -n 1 "$ev" 2>/dev/null | jq -r ".session | length" 2>/dev/null)" = "200" ]'
rm -f "$ev"

input='{"session_id":5}'
hive_event session.start '{}' >/dev/null 2>&1
check "a numeric session_id is left out, not turned into text" \
  '[ "$(tail -n 1 "$ev" | jq -r ".session // \"none\"")" = "none" ]'
rm -f "$ev"

input='not json at all'
hive_event session.start '{}' >/dev/null 2>&1
check "input that isn't JSON still writes an event, without a session" \
  '[ "$(tail -n 1 "$ev" | jq -r ".session // \"none\"")" = "none" ]'
rm -f "$ev"

# ---- testlib.sh -----------------------------------------------------------------------------
check "testlib finds a Python 3" '[ -n "$PY" ] && "$PY" -c "import sys; sys.exit(sys.version_info[0] != 3)"'
case "$(command -v "$PY" 2>/dev/null)" in
  *WindowsApps*) bad "testlib picked the Microsoft Store stub as Python ($PY)" ;;
  *) ok "testlib doesn't pick the Microsoft Store stub" ;;
esac
out="$( (PY=""; need_python) 2>&1 )"; rc=$?
check "need_python with no Python fails with the reason" '[ "$rc" != 0 ] && [[ "$out" == *"Python 3 is needed"* ]]'

if can_readonly; then
  rd="$(mktemp -d)"; chmod 555 "$rd"
  check "can_readonly true: a read-only folder refuses a new file" '! { : > "$rd/x"; } 2>/dev/null'
  chmod 755 "$rd"; rm -rf "$rd"
else
  skip "can_readonly is false here (chmod doesn't stop writes: Windows, or root)"
fi
if can_symlink; then
  ln_d="$(mktemp -d)"; ln -s "$ln_d/nothing" "$ln_d/link"
  check "can_symlink true: a link to nothing is a real link" '[ -L "$ln_d/link" ]'
  rm -rf "$ln_d"
else
  skip "can_symlink is false here (no real symlinks on this system)"
fi

echo "---- $pass passed, $fail failed, $skipped skipped"
[ "$fail" = 0 ]
