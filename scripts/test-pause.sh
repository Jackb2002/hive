#!/usr/bin/env bash
# T14: the pause switch. A scratch project whose on_stop would fail and whose tree is dirty:
# paused, the Stop and SubagentStop gates exit 0 without running on_stop; resumed, they block (2).
# Nothing reaches the live hived: HIVE_DEFAULT_PORT is empty and the project is scratch.
here="$(cd "$(dirname "$0")" && pwd)"
fail=0
ok()  { echo "PASS: $1"; }
bad() { echo "FAIL: $1"; fail=1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
proj="$work/proj"; mkdir -p "$proj/.hive" "$work/tmp"
git -C "$proj" init -q
printf '[project]\nname = "pausetest"\n\n[checks]\non_stop = "touch ran-on-stop; exit 1"\nmax_stop_retries = 3\n' > "$proj/hive.toml"
echo dirty > "$proj/file.txt"

run() { # <script> <json input>  -> sets rc, err
  err="$(printf '%s' "$2" | env -i PATH="$PATH" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT="" \
    CLAUDE_PROJECT_DIR="$proj" bash "$here/$1" 2>&1 >/dev/null)"; rc=$?
}
stop='{"hook_event_name":"Stop","session_id":"s-pause"}'
sub='{"hook_event_name":"SubagentStop","session_id":"s-pause","agent_id":"a1","agent_type":"hive:implementer"}'
pause() { env -i PATH="$PATH" HOME="$HOME" HIVE_DEFAULT_PORT="" CLAUDE_PROJECT_DIR="$proj" bash "$here/pause.sh" "$@"; }

run gate.sh "$stop"; [ "$rc" = 2 ] && ok "unpaused Stop is blocked by failing on_stop" || bad "unpaused Stop rc=$rc"
rm -f "$proj/ran-on-stop"

out="$(pause pause test)"
echo "$out" | grep -q '^paused since' && ok "pause.sh pause says so" || bad "pause output: $out"
[ -f "$proj/.git/hive-paused" ] && ok "marker is in the git dir" || bad "no marker"
jq -e '.by == "test" and (.since | endswith("Z"))' "$proj/.git/hive-paused" >/dev/null && ok "marker is one JSON line with since and by" || bad "marker content"

run gate.sh "$stop"
[ "$rc" = 0 ] && ok "paused Stop exits 0" || bad "paused Stop rc=$rc ($err)"
echo "$err" | grep -q 'hive gate: paused' && ok "paused Stop says why" || bad "no paused message: $err"
[ ! -e "$proj/ran-on-stop" ] && ok "paused Stop did not run on_stop" || bad "on_stop ran while paused"

run gate.sh "$sub"
[ "$rc" = 0 ] && ok "paused SubagentStop (implementer) exits 0" || bad "paused SubagentStop rc=$rc ($err)"
[ ! -e "$proj/ran-on-stop" ] && ok "paused SubagentStop did not run on_stop" || bad "on_stop ran while paused"

# A linked worktree sees the same marker.
git -C "$proj" -c user.email=t@t -c user.name=t commit -q --allow-empty -m init
git -C "$proj" worktree add -q "$work/wt" -b wt 2>/dev/null
cp "$proj/hive.toml" "$work/wt/hive.toml"; echo dirty > "$work/wt/f.txt"
err="$(printf '%s' "$stop" | env -i PATH="$PATH" HOME="$HOME" TMPDIR="$work/tmp" HIVE_DEFAULT_PORT="" CLAUDE_PROJECT_DIR="$work/wt" bash "$here/gate.sh" 2>&1 >/dev/null)"; rc=$?
[ "$rc" = 0 ] && ok "a worktree of the project is paused too" || bad "worktree rc=$rc"

pause status | grep -q '^paused' && ok "status says paused" || bad "status"
pause resume | grep -q resumed && ok "resume says so" || bad "resume"
[ ! -e "$proj/.git/hive-paused" ] && ok "marker removed" || bad "marker still there"
grep -c '"kind":"project.paused"' "$proj/.hive/events.jsonl" | grep -qx 1 && ok "one project.paused event" || bad "paused event"
grep -c '"kind":"project.resumed"' "$proj/.hive/events.jsonl" | grep -qx 1 && ok "one project.resumed event" || bad "resumed event"

run gate.sh "$stop"; [ "$rc" = 2 ] && ok "resumed Stop is blocked again" || bad "resumed Stop rc=$rc"
[ -e "$proj/ran-on-stop" ] && ok "resumed Stop ran on_stop" || bad "on_stop did not run after resume"

exit $fail
