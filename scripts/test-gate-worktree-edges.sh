#!/usr/bin/env bash
# Odd cases of scripts/test-gate-worktree.sh, from its review: a pass that no longer holds, taking
# over or losing a worktree, projects in subfolders. The same set-up and the same scratch rules.
here="$(cd "$(dirname "$0")" && pwd)"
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

# A pass doesn't outlive a failure of the same files (broken-ignored is in .gitignore).
printf '[project]\nname = "wt"\n\n[checks]\non_edit = "touch formatted"\non_stop = "echo x >> ran; test ! -e broken && test ! -e broken-ignored"\nmax_stop_retries = 3\n' > "$main/hive.toml"
g commit -qam checks; g -C "$a" merge -q main; g -C "$b" merge -q main
start one "$a"; echo two > "$a/sub/file.txt"
stop one "$a"; check "passes at first" "$rc" 0
touch "$a/broken-ignored"
stop one "$a"; check "the same files fail later" "$rc" 2
passed "$a" >/dev/null && bad "the old pass still counts after a failure" || ok "a failure takes the old pass away"
g -C "$a" commit -qam two
stop one "$a"; check "committing them doesn't get past the gate" "$rc" 2
rm -f "$a/broken-ignored"; stop one "$a"; check "it passes once fixed" "$rc" 0

# The files' id sees an edit of the same size made just after git wrote its index.
miss="$(CLAUDE_PROJECT_DIR="$b"; export CLAUDE_PROJECT_DIR; source "$here/lib.sh"; miss=0
  for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
    echo aaa > "$b/race.txt"; g -C "$b" add race.txt; x="$(hive_files_id)"
    echo aaa > "$b/race.txt"; g -C "$b" add race.txt; echo bbb > "$b/race.txt"; y="$(hive_files_id)"
    [ -n "$x" ] && [ "$x" != "$y" ] || miss=$((miss + 1))
  done; echo "$miss")"
check "no edit is missed" "$miss" 0
g -C "$b" rm -qf race.txt

# Nothing of its own to check: a worktree cut from somebody's failing branch.
touch "$b/broken"; g -C "$b" add -A; g -C "$b" commit -qm "failing work"
c="$main/.claude/worktrees/t3-c"; g worktree add -q "$c" -b claude/t3-c claude/t2-b
start fresh "$c"; stop fresh "$c"; check "commits from before the session began don't block it" "$rc/$(runs "$c")" 0/0
passed "$c" >/dev/null && bad "gate-passed says they passed" || ok "gate-passed says they haven't passed"
echo more > "$c/more.txt"; g -C "$c" add -A; g -C "$c" commit -qm more
stop fresh "$c"; check "its own commit on top is checked" "$rc/$(runs "$c")" 2/1

# Taking over a worktree.
start organiser "$main"
stop organiser "$c"; check "a live child's worktree isn't the organiser's to answer for" "$rc/$(runs "$c")" 0/1
end fresh "$c"
stop organiser "$c"; check "an ended child's worktree is checked for whoever works in it" "$rc/$(runs "$c")" 2/2
start fresh "$c"; stop fresh "$main"; check "a resumed child keeps its worktree" "$rc/$(runs "$c")" 2/3
hook lifecycle.sh SessionStart cleared "$c" '{"source":"clear"}'
stop cleared "$main"; check "a cleared session standing in a child's worktree didn't begin there" "$rc" 0

# A child whose worktree is gone, standing in another's.
d="$main/.claude/worktrees/t4-d"; g worktree add -q "$d" -b claude/t4-d; start gone "$d"
g worktree remove --force "$d"
stop gone "$c"; check "a child whose worktree is gone isn't gated on another's" "$rc/$(runs "$c")" 0/3

# A terminal session started inside a worktree: CLAUDE_PROJECT_DIR is the worktree.
e="$main/.claude/worktrees/t5-e"; g worktree add -q "$e" -b claude/t5-e
env_dir="$e" start term "$e"; touch "$e/broken"
env_dir="$e" stop term "$e"; check "a terminal session in a worktree is gated on it" "$rc/$(runs "$e")" 2/1
stop organiser "$e"; check "and the organiser isn't" "$rc/$(runs "$e")" 0/1

# Editing a main-checkout file from a child formats the main checkout.
rm -f "$main/formatted" "$c/formatted"
hook post-edit.sh PostToolUse fresh "$c" "$(MSYS2_ARG_CONV_EXCL='*' jq -cn --arg f "$(native "$main/sub")/file.txt" '{tool_input: {file_path: $f}}')"
[ -e "$main/formatted" ] && [ ! -e "$c/formatted" ] && ok "a main-checkout file is formatted there" || bad "formatting ran in the wrong copy"

# Two projects in subfolders of one repo.
r="$work/mono"; mkdir -p "$r/app/deep" "$r/lib"; g init -q -b main "$r"
printf 'ran\n.hive/\n' > "$r/.gitignore"
printf '[project]\nname = "app"\n[checks]\non_stop = "echo x >> ran"\n' > "$r/app/hive.toml"
printf '[project]\nname = "lib"\n[checks]\non_stop = "echo x >> ran; false"\n' > "$r/lib/hive.toml"
g -C "$r" add -A; g -C "$r" commit -qm init; g -C "$r" worktree add -q "$work/mono-wt" -b work
w="$work/mono-wt"; echo x > "$w/app/x"; echo x > "$w/lib/x"; g -C "$w" add -A; g -C "$w" commit -qm work
env_dir="$r/app" stop m1 "$w/app"; check "a project in a subfolder is checked in its worktree" "$rc/$(runs "$w/app")" 0/1
(cd "$w/app/deep" 2>/dev/null || cd "$w/app"; bash "$here/gate-passed.sh" >/dev/null) && ok "gate-passed finds the subfolder's project" || bad "gate-passed in a subfolder"
env_dir="$r/lib" stop m2 "$w/lib"; check "one project's pass isn't the other's" "$rc/$(runs "$w/lib")" 2/1

# Many old session files don't slow a stop down.
i=0; while [ $i -lt 300 ]; do printf '/nowhere/%s\n\n' $i > "$main/.git/hive-hooks/session-old$i"; i=$((i + 1)); done
from=$SECONDS; stop organiser "$c"; took=$((SECONDS - from))
[ "$took" -le 6 ] && ok "300 session files: ${took}s" || bad "300 session files: ${took}s"

exit $fail
