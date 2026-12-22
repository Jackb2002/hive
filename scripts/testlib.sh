# Shared by scripts/test-*.sh (not a test itself): finds Python and tries what this system can do,
# so a check it can't run is skipped with its reason instead of failing or passing by accident.

# PY: a Python 3 that runs (`python3`, else `python`; on Windows `python3` can be a Store stub
# that only prints a message). Empty when there is none.
PY=""
for py_candidate in python3 python; do
  if "$py_candidate" -c 'import sys; sys.exit(sys.version_info[0] != 3)' >/dev/null 2>&1; then
    PY="$py_candidate"; break
  fi
done
need_python() { [ -n "$PY" ] || { echo "FAIL: Python 3 is needed (python3 or python)"; exit 1; }; }

# can_readonly: chmod really stops a write into a folder (not on Windows, not as root).
can_readonly() {
  local d rc=1
  d="$(mktemp -d)" || return 1
  chmod 555 "$d" && ! { : > "$d/probe"; } 2>/dev/null && rc=0
  chmod 755 "$d"; rm -rf "$d"
  return "$rc"
}

# can_unreadable: chmod really stops a file being read.
can_unreadable() {
  local f rc=1
  f="$(mktemp)" || return 1
  echo x > "$f"; chmod 000 "$f" && ! cat "$f" >/dev/null 2>&1 && rc=0
  chmod 600 "$f"; rm -f "$f"
  return "$rc"
}

# can_symlink: `ln -s` makes a real link, also one to nothing (Git Bash on Windows copies the
# target, or fails when there is none).
can_symlink() {
  local d rc=1
  d="$(mktemp -d)" || return 1
  ln -s "$d/nothing" "$d/link" 2>/dev/null && [ -L "$d/link" ] && rc=0
  rm -rf "$d"
  return "$rc"
}

# can_limit_file_size: Python can cap how large a file a command may write (RLIMIT_FSIZE), which
# stands in for a full disk. Windows has no such limit.
can_limit_file_size() {
  [ -n "$PY" ] || return 1
  "$PY" -c 'import resource; resource.setrlimit(resource.RLIMIT_FSIZE, resource.getrlimit(resource.RLIMIT_FSIZE))' >/dev/null 2>&1
}
