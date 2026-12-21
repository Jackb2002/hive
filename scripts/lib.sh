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

# hive_paused_file: path of the pause marker, `hive-paused` in the git common dir (the main
# checkout's .git, so every worktree of the project sees the same state). Empty outside git.
hive_paused_file() {
  local d
  d="$(git -C "$PROJECT_DIR" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || return 0
  [ -n "$d" ] && printf '%s\n' "$d/hive-paused"
}

# hive_paused: succeeds when the project is paused (the marker exists). No network call.
hive_paused() {
  local f
  f="$(hive_paused_file)"
  [ -n "$f" ] && [ -e "$f" ]
}
