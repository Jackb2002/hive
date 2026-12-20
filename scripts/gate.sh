#!/usr/bin/env bash
# Stop: run checks.on_stop before the agent may finish.
# Exit 2 blocks the stop and sends the errors to Claude. Gives up after max_stop_retries blocks.
source "$(dirname "$0")/lib.sh"
input="$(cat)"
[ -f "$HIVE_TOML" ] || exit 0

# /hive:review is running agents that may still be writing files: don't judge half-written work.
# The skill creates this marker before starting them and removes it once both report back.
# A marker older than 60 minutes is treated as left over from a crashed review.
marker="$(git -C "$PROJECT_DIR" rev-parse --absolute-git-dir 2>/dev/null)/hive-reviewing"
if [ -f "$marker" ] && [ -z "$(find "$marker" -mmin +60 2>/dev/null)" ]; then
  echo "hive gate: skipped while /hive:review agents are running." >&2
  exit 0
fi

# Nothing changed in the working tree: nothing to check.
if [ -z "$(git -C "$PROJECT_DIR" status --porcelain 2>/dev/null)" ]; then
  exit 0
fi

cmd="$(hive_get on_stop)"
[ -n "$cmd" ] || exit 0
max="$(hive_get max_stop_retries)"; max="${max:-3}"

session="$(printf '%s' "$input" | sed -n -E 's/.*"session_id"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/p')"
counter="${TMPDIR:-/tmp}/hive-gate-${session:-unknown}"

if out="$(cd "$PROJECT_DIR" && bash -c "$cmd" 2>&1)"; then
  rm -f "$counter"
  exit 0
fi

tries=$(( $(cat "$counter" 2>/dev/null || echo 0) + 1 ))
echo "$tries" > "$counter"
if [ "$tries" -gt "$max" ]; then
  rm -f "$counter"
  echo "hive gate: still failing after $max attempts; stopping so a person can look." >&2
  exit 0
fi

echo "hive gate failed (attempt $tries of $max): $cmd" >&2
echo "$out" | tail -n 60 >&2
echo "Fix these before finishing. Don't weaken or delete tests." >&2
exit 2
