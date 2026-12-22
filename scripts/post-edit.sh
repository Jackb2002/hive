#!/usr/bin/env bash
# PostToolUse: run checks.on_edit (fast formatting). Exit 2 sends output back to Claude.
source "$(dirname "$0")/lib.sh"
input="$(cat)"
[ -f "$HIVE_TOML" ] || exit 0
# Format the copy the edited file is in, else the session's own.
edited="$(command -v jq >/dev/null && printf '%s' "$input" | jq -r '.tool_input.file_path? // empty | strings' 2>/dev/null | tr -d '\r')"
[ -z "$edited" ] || edited="$(dirname -- "${edited//\\//}")"
hive_use_session_dir "$edited"
cmd="$(hive_get on_edit)"
[ -n "$cmd" ] || exit 0

if ! out="$(cd "$PROJECT_DIR" && bash -c "$cmd" 2>&1)"; then
  echo "hive on_edit check failed: $cmd" >&2
  echo "$out" | tail -n 40 >&2
  exit 2
fi
exit 0
