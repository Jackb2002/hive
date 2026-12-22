#!/usr/bin/env bash
# For /hive:build: did the stop gate really pass the files in this folder as they are now?
# Prints `passed <when>` and exits 0, or says it didn't and exits 1. Runs no checks itself.
here="$(cd "$(dirname "$0")" && pwd)"
unset CLAUDE_PROJECT_DIR   # the app points it at the main checkout; this is about the current folder
cd "$(git rev-parse --show-toplevel 2>/dev/null || pwd)" || exit 1
source "$here/lib.sh"
[ -f "$HIVE_TOML" ] || { echo "no hive.toml in $PROJECT_DIR"; exit 1; }
if at="$(hive_passed_at "$(hive_files_id)")"; then echo "passed $at"; exit 0; fi
echo "not passed: the gate has no pass for these files (it was skipped, failed, or they changed since)"
exit 1
