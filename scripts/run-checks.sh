#!/usr/bin/env bash
# hive's own on_stop checks (docs/install.md#hives-own-checks): script syntax, clippy, every
# hived test. `cargo test` runs one test file at a time, and most of their time is waiting, so
# this builds them with cargo and then runs several files at once, the slowest first.
#   scripts/run-checks.sh [files at once]     (default: a quarter of the cores, 2 to 4)
# A file counts as passed only when it exits 0 and prints its `test result: ok` line, and
# every file cargo built must have run. Failed files' output comes last.

# One test file, as the `xargs` below starts it.
if [ "${1:-}" = --one ]; then
  bin="$3"; name="${bin##*/}"; name="${name%.exe}"
  start=$SECONDS
  "$bin" > "$2/$name.log" 2>&1 < /dev/null; rc=$?
  counts="$(sed -n 's/^test result: ok\. \([0-9]* passed\); 0 failed; \([0-9]* ignored\).*/\1 \2/p' "$2/$name.log" | tail -n 1)"
  [ "$rc" -ne 0 ] || [ -n "$counts" ] || rc="0 but no result line"
  # name, seconds, passed, "passed", ignored, "ignored" / name, seconds, "failed", why
  if [ -n "$counts" ] && [ "$rc" = 0 ]; then line="$name $((SECONDS - start)) $counts"
  else line="$name $((SECONDS - start)) failed exit $rc"; fi
  printf '%s\n' "$line" > "$2/$name.done"
  exit 0
fi

set -o pipefail
self="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/run-checks.sh"
cd "$(dirname "$self")/.." || exit 1
command -v jq > /dev/null || { echo "run-checks: jq is needed" >&2; exit 1; }

for f in scripts/*.sh; do bash -n "$f" || exit 1; done
cd hived || exit 1
cargo clippy --all-targets -- -D warnings || exit 1

out="$(mktemp -d)" || exit 1
trap 'rm -rf "$out"' EXIT
trap 'exit 130' INT TERM

# Cargo's own list of what it built; compile errors still go to stderr.
cargo test --no-run --message-format=json-render-diagnostics > "$out/built.json" || exit 1
jq -r 'select(.reason == "compiler-artifact" and .profile.test and .executable) | .executable' \
  "$out/built.json" | tr -d '\r' > "$out/bins" || { echo "run-checks: can't read cargo's list" >&2; exit 1; }
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) tr '\\' '/' < "$out/bins" > "$out/b" && mv "$out/b" "$out/bins" ;; esac
total="$(grep -c . "$out/bins")"
[ "$total" -gt 0 ] || { echo "run-checks: cargo built no tests" >&2; exit 1; }

# Slowest first, by the last run's times, so none is left running alone at the end. A file with
# no time yet goes before them all.
times="$(head -n 1 "$out/bins" | sed 's|/debug/.*|/debug|')/hive-check-times"
[ -f "$times" ] && cp "$times" "$out/times" || : > "$out/times"
awk 'FILENAME ~ /times$/ { t[$1] = $2; next }
  { n = $0; sub(/.*\//, "", n); sub(/\.exe$/, "", n); sub(/-[0-9a-f]*$/, "", n)
    print ((n in t) ? t[n] : 99999) "\t" $0 }' "$out/times" "$out/bins" | sort -s -rn -k1,1 | cut -f2- > "$out/order"

jobs="${1:-}"
if [ -z "$jobs" ]; then
  cores="$(getconf _NPROCESSORS_ONLN 2> /dev/null || nproc 2> /dev/null || echo 4)"
  jobs=$((cores / 4)); [ "$jobs" -ge 2 ] || jobs=2; [ "$jobs" -le 4 ] || jobs=4
fi
mkdir "$out/runs" "$out/Temp" || exit 1
# The tests' temporary folders go in one of this run's own, removed with it. Many are named after
# the process id, which systems reuse, so a test could meet what an earlier run left behind.
# Named `Temp`: scratch_windows_spellings tests a sibling called `Temp2-…`.
export TMPDIR="$out/Temp" TMP="$out/Temp" TEMP="$out/Temp"
tr '\n' '\0' < "$out/order" | xargs -0 -n 1 -P "$jobs" bash "$self" --one "$out/runs"
ran_rc=$?
cat "$out/runs"/*.done > "$out/results" 2> /dev/null
cargo test --doc > "$out/doc.log" 2>&1; doc=$?

ran="$(grep -c . "$out/results")"
failed="$(awk '$3 == "failed" { print $1 }' "$out/results")"
awk '$3 != "failed" { p += $3; i += $5 } END { printf "%d passed, %d ignored in %d test files\n", p, i, NR }' "$out/results"
sort -rn -k2,2 "$out/results" | head -n 5 | awk '{ printf "  %3ds %s\n", $2, $1 }'
if [ "$ran_rc" -eq 0 ] && [ "$ran" -eq "$total" ] && [ -z "$failed" ] && [ "$doc" -eq 0 ]; then
  [ -d "$(dirname "$times")" ] && awk '{ n = $1; sub(/-[0-9a-f]*$/, "", n); print n, $2 }' "$out/results" > "$times"
  exit 0
fi
[ "$doc" -eq 0 ] || { echo "== doc tests failed"; cat "$out/doc.log"; }
for n in $failed; do echo "== $n failed"; cat "$out/runs/$n.log"; grep "^$n " "$out/results"; done
[ "$ran" -eq "$total" ] && [ "$ran_rc" -eq 0 ] || echo "run-checks: only $ran of $total test files finished (xargs $ran_rc)"
exit 1
