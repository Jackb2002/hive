#!/usr/bin/env bash
# Sessions that end, resume or clear around the gate in a worktree, and a repo kept under a folder
# named `worktrees`. From the second review of scripts/test-gate-worktree.sh's fix.
here="$(cd "$(dirname "$0")" && pwd)"
source "$here/testlib-worktree.sh"

# /clear in a child: the old id ends, a new one starts in the same worktree.
touch "$a/broken"
start old "$a"; stop old "$a"; check "a child with failing work is blocked" "$rc/$(runs "$a")" 2/1
end old "$a"; hook lifecycle.sh SessionStart new "$a" '{"source":"clear"}'
check "session.end still carries the task's branch" "$(events session.end)" claude/t1-a
stop new "$main"; check "after /clear the new session answers for the worktree" "$rc/$(runs "$a")" 2/2

# Committing the failure and starting again doesn't make it somebody else's.
g -C "$a" add -A; g -C "$a" commit -qm failing
stop new "$a"; check "committed, it is still blocked" "$rc/$(runs "$a")" 2/3
end new "$a"; hook lifecycle.sh SessionStart newer "$a" '{"source":"clear"}'
stop newer "$a"; check "and still after another /clear" "$rc/$(runs "$a")" 2/4
g -C "$a" rm -q broken; g -C "$a" commit -qm fixed
stop newer "$a"; check "fixed, it passes" "$rc/$(runs "$a")" 0/5
[ ! -e "$(git -C "$a" rev-parse --absolute-git-dir)/hive-hooks/failed" ] && ok "a pass clears the failure" || bad "the failure is still noted"

# A resume whose old process ends late: SessionStart, then SessionEnd, with the same id.
start child-b "$b"; touch "$b/broken"
hook lifecycle.sh SessionStart child-b "$b" '{"source":"resume"}'; end child-b "$b"
stop child-b "$main"; check "a late SessionEnd doesn't lose the session its worktree" "$rc/$(runs "$b")" 2/1

# A repo under a folder named worktrees is a main checkout like any other.
r="$work/worktrees/proj"; mkdir -p "$r"; cp "$main/hive.toml" "$main/.gitignore" "$r/"
g init -q -b main "$r"; g -C "$r" add -A; g -C "$r" commit -qm init
g -C "$r" worktree add -q "$work/worktrees/proj-t1" -b t1; t="$work/worktrees/proj-t1"
env_dir="$r" start w "$t"; touch "$t/broken"
env_dir="$r" stop w "$t"; check "its worktree is gated" "$rc/$(runs "$t")" 2/1
rm -f "$t/broken"; echo x > "$t/x"
env_dir="$r" stop w "$t"; passed "$t" >/dev/null && ok "and can pass" || bad "gate-passed there"
echo x > "$r/x"; env_dir="$r" stop o "$r"; check "so is its main checkout" "$rc/$(runs "$r")" 0/1
check "nothing is written outside the repo" "$(ls -d "$work/hive-hooks" "$work/worktrees/hive-hooks" 2>/dev/null)" ""

# An ignored events file in the worktree itself (a terminal session, with hived away).
mkdir -p "$a/.hive"; echo '{}' > "$a/.hive/events.jsonl"; echo y > "$a/y"
n="$(runs "$a")"; stop newer "$a"; stop newer "$a"
passed "$a" >/dev/null && ok "a pass is recorded beside an ignored events file" || bad "no pass recorded beside an ignored events file"
g -C "$a" add -A; g -C "$a" commit -qm y; stop newer "$a"
check "and its commit isn't checked again" "$rc/$(($(runs "$a") - n))" 0/2

# Somebody else's failing commits: trying something and undoing it doesn't make them yours.
touch "$b/broken"; g -C "$b" add -A; g -C "$b" commit -qm "failing work"
c="$main/.claude/worktrees/t3-c"; g worktree add -q "$c" -b claude/t3-c claude/t2-b
start child-c "$c"; echo z > "$c/z"; stop child-c "$c"; check "an edit on top of failing commits is checked" "$rc" 2
rm -f "$c/z"; stop child-c "$c"; check "undone, the session is let go" "$rc" 0

# Two projects in one repo each keep their own failure.
r="$work/mono"; mkdir -p "$r/app" "$r/lib"; printf 'ran\n.hive/\n' > "$r/.gitignore"
for p in app lib; do printf '[project]\nname = "%s"\n[checks]\non_stop = "echo x >> ran; false"\n' $p > "$r/$p/hive.toml"; done
g init -q -b main "$r"; g -C "$r" add -A; g -C "$r" commit -qm init; g -C "$r" worktree add -q "$work/mono-wt" -b work
w="$work/mono-wt"; echo x > "$w/app/x"; g -C "$w" add -A; g -C "$w" commit -qm x
env_dir="$r/app" stop m1 "$w/app"; env_dir="$r/lib" stop m2 "$w/lib"
env_dir="$r/app" start m3 "$w/app"; env_dir="$r/app" stop m3 "$w/app"
check "one project's failure doesn't replace the other's" "$rc" 2

exit $fail
