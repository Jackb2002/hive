#!/usr/bin/env bash
# PostToolUse: run checks.on_edit (fast formatting). Exit 2 sends output back to Claude.
source "$(dirname "$0")/lib.sh"
input="$(cat)"
[ -f "$HIVE_TOML" ] || exit 0
hive_use_session_dir edit   # the copy the edited file is in
cmd="$(hive_get on_edit)"
[ -n "$cmd" ] || exit 0

if ! out="$(cd "$PROJECT_DIR" && bash -c "$cmd" 2>&1)"; then
  echo "hive on_edit check failed: $cmd" >&2
  echo "$out" | tail -n 40 >&2
  exit 2
fi
exit 0
