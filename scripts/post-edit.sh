#!/usr/bin/env bash
# PostToolUse: run checks.on_edit (fast formatting). Exit 2 sends output back to Claude.
source "$(dirname "$0")/lib.sh"
cat > /dev/null  # hook input on stdin isn't needed
[ -f "$HIVE_TOML" ] || exit 0
cmd="$(hive_get on_edit)"
[ -n "$cmd" ] || exit 0

if ! out="$(cd "$PROJECT_DIR" && bash -c "$cmd" 2>&1)"; then
  echo "hive on_edit check failed: $cmd" >&2
  echo "$out" | tail -n 40 >&2
  exit 2
fi
exit 0
