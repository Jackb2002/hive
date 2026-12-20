#!/usr/bin/env bash
# For skills: append one event to .hive/events.jsonl (format: docs/events.md).
#   event.sh <kind> [data-json] [task]
#   e.g. event.sh task.stage '{"from":"building","to":"review"}' T3
# Hooks don't use this: they call hive_event from scripts/events.sh directly.
source "$(dirname "$0")/lib.sh"
source "$(dirname "$0")/events.sh"
[ $# -gt 0 ] || { echo "usage: event.sh <kind> [data-json] [task]" >&2; exit 0; }
hive_event "$1" "${2:-}" "" "" "${3:-}"
exit 0
