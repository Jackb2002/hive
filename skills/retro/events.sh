#!/usr/bin/env bash
# For /hive:retro: print the project's events as JSON lines, oldest first (docs/events.md).
#   events.sh [project-root]
# From hived's GET /api/projects/{p}/events when it answers, else from .hive/events.jsonl.
# Says on stderr which source it used: "source: hived" or "source: file (<why>)".
set -u
root="${1:-$PWD}"
toml="$root/hive.toml"
[ -f "$toml" ] || { echo "no hive.toml in $root" >&2; exit 1; }
command -v jq >/dev/null || { echo "jq is needed" >&2; exit 1; }
project="$(awk -F'"' '/^[[:space:]]*\[/ { in_p = ($0 ~ /^[[:space:]]*\[project\]/) }
  in_p && /^[[:space:]]*name[[:space:]]*=/ { print $2; exit }' "$toml")"
[ -n "$project" ] || { echo "hive.toml has no project.name" >&2; exit 1; }
port="${HIVE_PORT:-7473}"

from_file() {
  echo "source: file ($1)" >&2
  [ -f "$root/.hive/events.jsonl" ] && jq -cR 'fromjson? | select(type == "object")' "$root/.hive/events.jsonl" 2>/dev/null
  exit 0
}

[[ "$port" =~ ^[0-9]+$ ]] && command -v curl >/dev/null || from_file "no curl or bad HIVE_PORT"
tmp="$(mktemp)"; trap 'rm -f "$tmp" "$tmp.page" "$tmp.lines"' EXIT
after=0
while :; do
  code="$(curl -q -s -o "$tmp.page" -w '%{http_code}' --noproxy '*' --connect-timeout 0.5 --max-time 20 \
    "http://127.0.0.1:$port/api/projects/$project/events?after=$after&limit=1000" 2>/dev/null)"
  if [ "$code" != 200 ]; then
    if [ "$after" = 0 ]; then
      case "$code" in
        000) from_file "hived isn't running on port $port" ;;
        404) from_file "hived has no events route, or doesn't know $project (HTTP 404)" ;;
        *) from_file "hived answered HTTP $code" ;;
      esac
    fi
    echo "hived failed part way (HTTP $code after event $after); later events are missing" >&2
    break
  fi
  # The route answers an array; accept {"events": [...]} too.
  jq -c 'if type == "object" then .events else . end | .[]' "$tmp.page" > "$tmp.lines" 2>/dev/null \
    || { [ "$after" = 0 ] && from_file "hived's answer wasn't JSON"; break; }
  n="$(wc -l < "$tmp.lines" | tr -d ' ')"
  cat "$tmp.lines" >> "$tmp"
  rm -f "$tmp.lines"
  [ "$n" -lt 1000 ] && break
  after="$(tail -n 1 "$tmp" | jq -r '.id // empty')"
  [ -n "$after" ] || break
done
echo "source: hived" >&2
cat "$tmp"
