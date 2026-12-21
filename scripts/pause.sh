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
    # noclobber creates the marker with O_EXCL: of two pauses at once only one writes it (and
    # sends the event), and an existing symlink at its path is never written through.
    since="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    if ( set -o noclobber; printf '{"since":"%s","by":"%s"}\n' "$since" "$by" > "$file" ) 2>/dev/null; then
      hive_event project.paused "{\"by\":\"$by\"}" you
      echo "paused since $since by $by"
    elif hive_paused; then
      echo "already paused: $(cat "$file" 2>/dev/null)"
    else
      echo "hive pause: can't write $file" >&2; exit 1
    fi ;;
  resume)
    # Whatever is at the marker's path counts as paused (hive_paused), so it is what goes. A plain
    # rm (no -f) fails for the loser of two resumes at once, so only one sends the event.
    if [ -d "$file" ] && [ ! -L "$file" ]; then removed() { rm -r "$file" 2>/dev/null; }
    else removed() { rm "$file" 2>/dev/null; }; fi
    if removed; then
      hive_event project.resumed "{\"by\":\"$by\"}" you
      echo "resumed"
    elif hive_paused; then
      echo "hive pause: can't remove $file" >&2; exit 1
    else
      echo "was not paused"
    fi ;;
  status)
    if hive_paused; then echo "paused: $(cat "$file" 2>/dev/null)"; else echo "not paused"; fi ;;
  *) echo "usage: pause.sh <pause|resume|status> [by]" >&2; exit 2 ;;
esac
