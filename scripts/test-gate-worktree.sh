#!/usr/bin/env bash
# The gate, formatting and events use the session's own worktree. The desktop app gives such a
# session the main checkout as CLAUDE_PROJECT_DIR and its worktree only as `cwd` in the hook input;
# until 2026-12-22 the gate looked at the main checkout, found it clean and skipped.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib-worktree.sh"

# A child in its worktree.
start child-a "$a"
check "session.start carries the task's branch" "$(events session.start)" claude/t1-a
stop child-a "$a"; check "a worktree with nothing done isn't checked" "$rc/$(runs "$a")" 0/0
passed "$a" >/dev/null && bad "gate-passed says passed with no run" || ok "gate-passed says no when the gate skipped"

echo two > "$a/sub/file.txt"; touch "$a/broken"
stop child-a "$a"; check "uncommitted failing work is blocked" "$rc" 2
check "the checks ran in the worktree, not in the main checkout" "$(runs "$a")/$(runs "$main")" 1/0
check "gate.run carries the task's branch" "$(events gate.run)" claude/t1-a
passed "$a" >/dev/null && bad "gate-passed says passed after a failure" || ok "gate-passed says no after a failure"

g -C "$a" add -A; g -C "$a" commit -qm broken
stop child-a "$a"; check "committed failing work is blocked too" "$rc" 2

g -C "$a" rm -q broken; echo three > "$a/new.txt"
stop child-a "$a/sub"; check "fixed work passes, from a subfolder" "$rc/$(runs "$a")" 0/3
passed "$a/sub" | grep -q '^passed 20' && ok "gate-passed says when it passed" || bad "gate-passed after a pass"
g -C "$a" add -A; g -C "$a" commit -qm fixed
stop child-a "$a"; check "committing the files that passed doesn't run them again" "$rc/$(runs "$a")" 0/3
passed "$a" >/dev/null && ok "gate-passed holds after the commit" || bad "gate-passed after the commit"
echo four > "$a/new.txt"
passed "$a" >/dev/null && bad "gate-passed holds after a new edit" || ok "a new edit is not passed"
g -C "$a" commit -qam more
stop child-a "$a"; check "a new commit is checked" "$rc/$(runs "$a")" 0/4
check "the index and objects are left as they were" "$(g -C "$a" status --porcelain)" ""

# Its implementer.
echo five > "$a/new.txt"; touch "$a/broken"
hook gate.sh SubagentStop child-a "$a" '{"agent_type":"hive:implementer","agent_id":"i1"}'
check "the implementer is gated on the worktree" "$rc/$(runs "$a")" 2/5
hook gate.sh SubagentStop child-a "$a" '{"agent_type":"hive:tester","agent_id":"t1"}'
check "the tester still isn't" "$rc/$(runs "$a")" 0/5
touch "$(git -C "$a" rev-parse --absolute-git-dir)/hive-agents-running"
stop child-a "$a"; check "the worktree's agents-running marker is seen" "$rc/$(runs "$a")" 0/5
rm -f "$(git -C "$a" rev-parse --absolute-git-dir)/hive-agents-running"

# Sessions that wander.
stop child-a "$main"; check "a child standing in the main checkout is still gated on its own copy" "$rc/$(runs "$a")" 2/6
start child-b "$b"
stop child-b "$a"; check "a child standing in another's worktree isn't gated on it" "$rc/$(runs "$a")/$(runs "$b")" 0/6/0
start organiser "$main"
stop organiser "$a"; check "the organiser standing in a child's worktree isn't gated on it" "$rc/$(runs "$a")/$(runs "$main")" 0/6/0
stop organiser "$work/other"; check "another repo is ignored" "$rc/$(runs "$main")" 0/0
stop organiser "$work/gone"; check "a folder that isn't there is ignored" "$rc/$(runs "$main")" 0/0
c="$main/.claude/worktrees/t3-c"; g worktree add -q "$c" -b claude/t3-c; touch "$c/broken"
stop organiser "$c"; check "a session that moved into a new worktree is gated on it" "$rc/$(runs "$c")" 2/1
stop unknown "$c"; check "a session from before this change goes by its folder" "$rc/$(runs "$c")" 2/2

# The main checkout itself.
echo dirty > "$main/sub/file.txt"
stop organiser "$main"; check "the main checkout is gated when it has changes" "$rc/$(runs "$main")" 0/1
g commit -qam "on main"
stop organiser "$main"; check "commits on the default branch aren't checked again" "$rc/$(runs "$main")" 0/1

# Formatting.
rm -f "$main/formatted"
hook post-edit.sh PostToolUse child-b "$b" "$(MSYS2_ARG_CONV_EXCL='*' jq -cn --arg f "$(native "$b/sub")/file.txt" '{tool_input: {file_path: $f}}')"
[ -e "$b/formatted" ] && [ ! -e "$main/formatted" ] && ok "an edit is formatted in the copy it was made in" || bad "formatting ran in the wrong copy"

# Pause covers every worktree; odd input changes nothing.
CLAUDE_PROJECT_DIR="$main" HIVE_DEFAULT_PORT="" bash "$here/pause.sh" pause test >/dev/null
n="$(runs "$c")"; stop organiser "$c"; check "paused: a worktree's gate lets go" "$rc/$(runs "$c")" "0/$n"
CLAUDE_PROJECT_DIR="$main" HIVE_DEFAULT_PORT="" bash "$here/pause.sh" resume test >/dev/null
hook gate.sh Stop odd "$main" '{"cwd":["x"],"session_id":7}'; check "odd input is let through" "$rc" 0
hook gate.sh Stop '../../x y' "$main"; check "an odd session id is let through" "$rc" 0
check "events stay in the main checkout's file" "$(ls "$a/.hive" "$b/.hive" "$c/.hive" 2>/dev/null)" ""

exit $fail
