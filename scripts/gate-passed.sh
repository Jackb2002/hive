#!/usr/bin/env bash
# For /hive:build: did the stop gate really pass the files in this folder as they are now?
# Prints `passed <when>` and exits 0, or says it didn't and exits 1. Runs no checks itself.
here="$(cd "$(dirname "$0")" && pwd)"
unset CLAUDE_PROJECT_DIR   # the app points it at the main checkout; this is about the current folder
# The project is the nearest folder up from here with a hive.toml, inside this checkout.
while [ ! -f hive.toml ] && [ ! -e .git ] && [ "$PWD" != / ]; do cd .. || exit 1; done
source "$here/lib.sh"
[ -f "$HIVE_TOML" ] || { echo "no hive.toml in $PROJECT_DIR"; exit 1; }
if at="$(hive_result_at passed "$(hive_files_id)")"; then echo "passed $at"; exit 0; fi
echo "not passed: the gate has no pass for these files (it was skipped, failed, or they changed since)"
exit 1
