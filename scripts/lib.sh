#!/usr/bin/env bash
# Shared helpers for hive hook scripts.
PROJECT_DIR="${CLAUDE_PROJECT_DIR:-$PWD}"
HIVE_TOML="$PROJECT_DIR/hive.toml"

# hive_get <key>: value of `key = "value"` or `key = 3` from hive.toml (first match).
# Handles a trailing `# comment`, CRLF line ends and `\"` / `\\` escapes in quoted values.
hive_get() {
  local v
  v="$(sed -n -E \
    -e "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*\"(([^\"\\\\]|\\\\.)*)\"[[:space:]]*(#.*)?\$/Q\1/p" \
    -e "s/^[[:space:]]*$1[[:space:]]*=[[:space:]]*([^\"#[:space:]]+)[[:space:]]*(#.*)?\$/U\1/p" \
    "$HIVE_TOML" 2>/dev/null | head -n 1)"
  case "$v" in
    Q*) v="${v#Q}"; v="${v//\\\"/\"}"; v="${v//\\\\/\\}" ;;
    U*) v="${v#U}" ;;
  esac
  printf '%s\n' "$v"
}

# hive_git <args>: git in the project folder. It changes into the folder rather than passing
# `git -C <folder>`: Git Bash on Windows doesn't convert a /c/... argument that holds a quote, so
# git.exe can't find such a folder. GIT_DIR and friends from the caller's environment (a git hook,
# say) are ignored: the answer is always about this project.
hive_git() (
  unset GIT_DIR GIT_WORK_TREE GIT_COMMON_DIR GIT_INDEX_FILE
  cd "$PROJECT_DIR" >/dev/null 2>&1 && git "$@"
)

# hive_paused_file: path of the pause marker, `hive-paused` in the git common dir (the main
# checkout's .git, so every worktree of the project sees the same state). Empty outside git.
# A relative answer (`.git`) is relative to $PROJECT_DIR.
hive_paused_file() {
  local d
  d="$(hive_git rev-parse --git-common-dir 2>/dev/null)" || return 0
  [ -n "$d" ] || return 0
  case "$d" in /* | [A-Za-z]:[/\\]*) ;; *) d="$PROJECT_DIR/$d" ;; esac
  printf '%s\n' "$d/hive-paused"
}

# hive_paused: succeeds when the project is paused: anything is at the marker's path (a file,
# a directory or a symlink, even a dangling one), as hived counts it. No network call.
hive_paused() {
  local f
  f="$(hive_paused_file)"
  [ -n "$f" ] && { [ -e "$f" ] || [ -L "$f" ]; }
}
