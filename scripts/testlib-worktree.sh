# Sourced by the scripts/test-gate-worktree*.sh tests: a scratch repo with two worktrees, and hooks
# run with the input the desktop app sends. The caller sets `here` to the scripts folder.
# Nothing reaches the live hived: HIVE_DEFAULT_PORT is empty, so events go to the scratch file.
fail=0
ok()  { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; fail=1; }
check() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (wanted '$3', got '$2')"; fi; }

work="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/tmp" "$work/other"
main="$work/my proj"; a="$main/.claude/worktrees/t1-a"; b="$main/.claude/worktrees/t2-b"
g() { git -c user.email=t@t -c user.name=t -c core.autocrlf=false "$@"; }
native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s' "$1"; fi; }

mkdir -p "$main/sub"; cd "$main" || exit 1
g init -q -b main .
printf '.claude/\n.hive/\nran\nformatted\nbroken-ignored\n' > .gitignore
printf '[project]\nname = "wt"\n\n[checks]\non_edit = "touch formatted"\non_stop = "echo x >> ran; test ! -e broken"\nmax_stop_retries = 3\n' > hive.toml
echo one > sub/file.txt
g add -A; g commit -qm init
g worktree add -q "$a" -b claude/t1-a; g worktree add -q "$b" -b claude/t2-b
g -C "$work/other" init -q .

# hook <script> <event> <session> <cwd> [extra json]: one hook as the app runs it. Sets rc, err.
hook() {
  local json
  json="$(MSYS2_ARG_CONV_EXCL='*' jq -cn --arg e "$2" --arg s "$3" --arg c "$(native "$4")" \
    '{hook_event_name: $e, session_id: $s, cwd: $c}')"
  json="$(jq -cn --argjson x "$json" --argjson y "${5:-{\}}" '$x + $y')"
  err="$(printf '%s' "$json" | env -i PATH="$PATH" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT="" \
    CLAUDE_PROJECT_DIR="${env_dir:-$main}" bash "$here/$1" 2>&1 >/dev/null)"; rc=$?
}
start() { hook lifecycle.sh SessionStart "$1" "$2"; }
stop() { hook gate.sh Stop "$1" "$2"; }
runs() { if [ -f "$1/ran" ]; then wc -l < "$1/ran" | tr -d ' '; else echo 0; fi; }
events() { jq -r --arg k "$1" 'select(.kind == $k) | .branch' "$main/.hive/events.jsonl" 2>/dev/null | tr -d '\r' | tail -1; }
passed() { (cd "$1" && CLAUDE_PROJECT_DIR="$main" bash "$here/gate-passed.sh"); }

end() { hook lifecycle.sh SessionEnd "$1" "$2"; }
