#!/usr/bin/env bash
# Tests for run-checks.sh: it must never pass when a test failed, crashed or didn't run.
# A copy of it runs in a scratch project with a pretend `cargo`; the real one isn't used.
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }

root="$tmp/my project"; bins="$root/target dir/debug/deps"
mkdir -p "$root/scripts" "$root/hived" "$bins" "$tmp/path"
cp "$here/run-checks.sh" "$root/scripts/"
cat > "$tmp/path/cargo" <<'C'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/calls"
case "$*" in
  clippy*) exit "${CLIPPY_RC:-0}" ;;
  *--no-run*)
    [ "${BUILD_RC:-0}" = 0 ] || { echo "error: no such name" >&2; exit "$BUILD_RC"; }
    echo '{"reason":"compiler-artifact","profile":{"test":false},"executable":"/not/a/test"}'
    echo '{"reason":"compiler-artifact","profile":{"test":true},"executable":null}'
    for b in "$BINS"/*; do
      [ -f "$b" ] || continue
      printf '{"reason":"compiler-artifact","profile":{"test":true},"executable":"%s"}\n' "$b"
    done
    echo '{"reason":"build-finished","success":true}' ;;
  *--doc*) echo "doc output"; exit "${DOC_RC:-0}" ;;
esac
C
chmod +x "$tmp/path/cargo"
bin() { printf '#!/usr/bin/env bash\n%s\n' "$2" > "$bins/$1"; chmod +x "$bins/$1"; }
ok='echo "test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s"'
reset() { rm -f "$bins"/* "$tmp/calls"; bin alpha-0a1b "$ok"; bin beta-2c3d "$ok"; }
# run [VAR=value ...]: sets $rc and $out
run() { out="$(cd "$tmp" && env PATH="$tmp/path:$PATH" FAKE="$tmp" BINS="$bins" "$@" bash "$root/scripts/run-checks.sh" 2>&1)"; rc=$?; }

reset; run A=1
check "all pass: exits 0" '[ $rc -eq 0 ]'
check "counts every file's tests" '[[ "$out" == *"6 passed, 2 ignored in 2 test files"* ]]'
check "keeps each file's time for the next run" 'grep -q "^alpha [0-9]" "$root/target dir/debug/hive-check-times"'
check "clippy denies warnings" 'grep -q "^clippy --all-targets -- -D warnings$" "$tmp/calls"'
check "doc tests run" 'grep -q "^test --doc$" "$tmp/calls"'

printf 'alpha 1\nbeta 9\n' > "$root/target dir/debug/hive-check-times"
bin alpha-0a1b "echo alpha >> '$tmp/started'; $ok"; bin beta-2c3d "echo beta >> '$tmp/started'; $ok"
bin new-4e5f "echo new >> '$tmp/started'; $ok"
out="$(cd "$tmp" && PATH="$tmp/path:$PATH" FAKE="$tmp" BINS="$bins" bash "$root/scripts/run-checks.sh" 1 2>&1)"
check "a file with no time first, then the slowest" '[ "$(tr "\n" " " < "$tmp/started")" = "new beta alpha " ]'

reset; bin alpha-0a1b "echo \"\$TMPDIR|\$TMP|\$TEMP\" > '$tmp/temps'; touch \"\$TMPDIR/left\" && echo made >> '$tmp/temps'; $ok"; run A=1
own="$(head -n 1 "$tmp/temps" | cut -d'|' -f1)"
check "the tests get a temporary folder of this run's own" '[ $rc -eq 0 ] && [ -n "$own" ] && [ "$own" != "${TMPDIR:-/tmp}" ] && [ "$(cat "$tmp/temps")" = "$own|$own|$own
made" ]'
check "and it is gone afterwards, leftovers included" '[ ! -e "$own" ]'

reset; bin beta-2c3d 'echo "thread panicked: the reason"; echo "test result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured"; exit 101'; run A=1
check "a failing test fails" '[ $rc -ne 0 ]'
check "and its output is shown" '[[ "$out" == *"beta-2c3d failed"*"the reason"* ]]'
reset; bin beta-2c3d "$ok; exit 3"; run A=1
check "passing tests but a bad exit fails" '[ $rc -ne 0 ]'
reset; bin beta-2c3d 'echo "running 3 tests"; exit 0'; run A=1
check "exit 0 with no result line fails" '[ $rc -ne 0 ] && [[ "$out" == *"no result line"* ]]'
reset; bin beta-2c3d 'kill -9 $$'; run A=1
check "a killed test file fails" '[ $rc -ne 0 ] && [[ "$out" == *"beta-2c3d failed"* ]]'
reset; bin beta-2c3d 'kill -9 $PPID'; run A=1
check "a file whose runner was killed fails" '[ $rc -ne 0 ] && [[ "$out" == *"only "*" of 2 test files finished"* ]]'
reset; rm -f "$bins"/*; run A=1
check "no test files at all fails" '[ $rc -ne 0 ] && [[ "$out" == *"built no tests"* ]]'
reset; run BUILD_RC=101
check "a compile error fails and is shown" '[ $rc -ne 0 ] && [[ "$out" == *"no such name"* ]]'
reset; run CLIPPY_RC=1
check "clippy failing fails before any test runs" '[ $rc -ne 0 ] && ! grep -q "^test" "$tmp/calls"'
reset; run DOC_RC=1
check "a failing doc test fails" '[ $rc -ne 0 ] && [[ "$out" == *"doc output"* ]]'
reset; echo 'if then' > "$root/scripts/broken.sh"; run A=1
check "a script with a syntax error fails" '[ $rc -ne 0 ] && [ ! -e "$tmp/calls" ]'
rm -f "$root/scripts/broken.sh"

[ $fails -eq 0 ] && echo "all passed" || { echo "$fails failed"; exit 1; }
