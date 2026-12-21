#!/usr/bin/env bash
# For the pause and resume skills: the project's pause switch (docs/components/hooks.md#pause).
#   pause.sh pause [by]    write the marker, send project.paused (once)
#   pause.sh resume [by]   remove the marker, send project.resumed (once)
#   pause.sh status        print `paused since <ts> by <who>` or `not paused`
# The marker is `hive-paused` in the git common dir: one JSON line {"since": <UTC ISO>, "by": <who>}.
# Works with or without hived; the event goes through hive_event like every other.
source "$(dirname "$0")/lib.sh"
source "$(dirname "$0")/events.sh"
cmd="${1:-status}"
by="$(printf '%s' "${2:-skill}" | tr -c 'A-Za-z0-9._ -' '_' | cut -c1-40)"
file="$(hive_paused_file)"
[ -f "$HIVE_TOML" ] || { echo "hive pause: no hive.toml in $PROJECT_DIR" >&2; exit 1; }
[ -n "$file" ] || { echo "hive pause: $PROJECT_DIR is not a git project" >&2; exit 1; }

case "$cmd" in
  pause)
    if [ -e "$file" ]; then
      echo "already paused: $(cat "$file")"
    else
      since="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
      printf '{"since":"%s","by":"%s"}\n' "$since" "$by" > "$file" || exit 1
      hive_event project.paused "{\"by\":\"$by\"}" you
      echo "paused since $since by $by"
    fi ;;
  resume)
    if [ -e "$file" ]; then
      rm -f "$file" || exit 1
      hive_event project.resumed "{\"by\":\"$by\"}" you
      echo "resumed"
    else
      echo "was not paused"
    fi ;;
  status)
    if [ -e "$file" ]; then echo "paused: $(cat "$file")"; else echo "not paused"; fi ;;
  *) echo "usage: pause.sh <pause|resume|status> [by]" >&2; exit 2 ;;
esac
