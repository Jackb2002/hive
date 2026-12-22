#!/usr/bin/env bash
# Renumbers the migrations a branch adds when the branch it merges into already uses their
# numbers (/hive:merge, after rebasing). A migration is a file `<number>_<name>` directly in a
# folder called `migrations`.
#
#   renumber-migrations.sh [--check] [-C <worktree>] [<base>]     <base> defaults to main
#
# Without --check: when any migration the branch adds in a folder has a number <base> uses
# there, every migration the branch adds in that folder gets the next free numbers after
# <base>'s highest, in their old order. The files are renamed with `git mv`, references to
# their names in the files the branch changed are updated, and everything is staged, not
# committed. <base>'s own migrations are never touched.
#
# Prints `renamed <old> -> <new>` per file, `updated <file>` per file with references, and
# `check: <file>:<line>: <text>` for added lines that still mention an old number: a person or
# agent has to look at those.
#
# Exit: 0 done (also when there was nothing to do); 1 with --check when a number is taken
# (prints `taken <file>`); 2 when it can't run.
#
# For bash 3.2 and later (macOS, Linux, Git Bash).
set -u
export LC_ALL=C

die() {
  echo "renumber-migrations: $*" >&2
  exit 2
}

check=0
dir=.
base=main
while [ $# -gt 0 ]; do
  case $1 in
    --check) check=1 ;;
    -C)
      [ $# -gt 1 ] || die "-C needs a folder"
      dir=$2
      shift
      ;;
    -*) die "unknown option $1" ;;
    *) base=$1 ;;
  esac
  shift
done

cd "$dir" 2>/dev/null || die "no folder $dir"
top=$(git rev-parse --show-toplevel 2>/dev/null) || die "$dir is not in a git worktree"
cd "$top" || die "can't enter $top"
git rev-parse --verify --quiet "$base^{commit}" >/dev/null || die "no commit $base"
if [ "$check" = 0 ] && [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  die "the worktree has uncommitted changes"
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/hive-renumber.XXXXXX") || die "no temp folder"
trap 'rm -rf "$tmp"' EXIT

# `<folder>/<number>_<name>`: sets mdir, mfile and mnum (as written, zeros included).
migration() {
  mfile=${1##*/}
  case $1 in
    */*) mdir=${1%/*} ;;
    *) return 1 ;;
  esac
  [ "${mdir##*/}" = migrations ] || return 1
  case $mfile in
    [0-9]*_*) ;;
    *) return 1 ;;
  esac
  mnum=${mfile%%_*}
  case $mnum in
    *[!0-9]*) return 1 ;;
  esac
  [ ${#mnum} -le 18 ]
}

# The paths a diff of the branch against <base> names, one per line, filtered by status.
changed() {
  git -c core.quotepath=false diff --no-renames --name-only --diff-filter="$1" "$base...HEAD" \
    || die "git diff failed"
}

changed A >"$tmp/added"
changed D >"$tmp/deleted"

# The folders with added migrations.
: >"$tmp/dirs"
while IFS= read -r path; do
  migration "$path" && printf '%s\n' "$mdir" >>"$tmp/dirs"
done <"$tmp/added"
sort -u "$tmp/dirs" >"$tmp/dirs.sorted"
if [ ! -s "$tmp/dirs.sorted" ]; then
  echo "no new migrations"
  exit 0
fi

# Numbers, as decimals, of the migrations among the paths on stdin that are in folder $1.
numbers_in() {
  while IFS= read -r p; do
    migration "$p" && [ "$mdir" = "$1" ] && echo $((10#$mnum))
  done
}

# The plan: `old-path<TAB>new-path<TAB>old-number` per file to rename.
: >"$tmp/plan"
taken=0
while IFS= read -r folder; do
  git -c core.quotepath=false ls-tree --name-only "$base" -- "$folder/" >"$tmp/base" \
    || die "can't list $folder on $base"
  numbers_in "$folder" <"$tmp/base" | sort -n -u >"$tmp/used"
  [ -s "$tmp/used" ] || continue
  highest=$(tail -n 1 "$tmp/used")
  # A number the branch deletes from here is a renamed base migration, not a new one.
  numbers_in "$folder" <"$tmp/deleted" >"$tmp/gone"

  : >"$tmp/new"
  while IFS= read -r path; do
    migration "$path" && [ "$mdir" = "$folder" ] || continue
    n=$((10#$mnum))
    if grep -qx "$n" "$tmp/gone"; then
      echo "check: $path: the branch also removes a migration numbered $mnum: not renumbered"
      continue
    fi
    printf '%s\t%s\n' "$n" "$path" >>"$tmp/new"
  done <"$tmp/added"

  clash=0
  while IFS='	' read -r n path; do
    if grep -qx "$n" "$tmp/used"; then
      clash=1
      [ "$check" = 1 ] && echo "taken $path"
    fi
  done <"$tmp/new"
  [ "$clash" = 1 ] || continue
  taken=1

  # Files sharing a number (an up and a down, say) keep sharing one.
  next=$highest
  last=
  sort -t '	' -k1,1n -k2 "$tmp/new" >"$tmp/ordered"
  while IFS='	' read -r n path; do
    migration "$path"
    if [ "$n" != "$last" ]; then
      next=$((next + 1))
      last=$n
    fi
    renamed=$folder/$(printf '%0*d' "${#mnum}" "$next")_${mfile#*_}
    [ "$renamed" = "$path" ] || printf '%s\t%s\t%s\n' "$path" "$renamed" "$mnum" >>"$tmp/plan"
  done <"$tmp/ordered"
done <"$tmp/dirs.sorted"

if [ "$check" = 1 ]; then
  [ "$taken" = 0 ] && echo "no migration number is taken"
  exit "$taken"
fi
if [ ! -s "$tmp/plan" ]; then
  echo "no migration number is taken"
  exit 0
fi

# Two passes, so a new name may be another file's old one.
i=0
while IFS='	' read -r old new num; do
  i=$((i + 1))
  git mv -- "$old" "$old.renumber-$i" || die "can't rename $old"
done <"$tmp/plan"
i=0
while IFS='	' read -r old new num; do
  i=$((i + 1))
  [ ! -e "$new" ] || die "$new already exists"
  git mv -- "$old.renumber-$i" "$new" || die "can't rename $old to $new"
  echo "renamed $old -> $new"
done <"$tmp/plan"

# References by name (`0009_add_x.sql`, or the stem `0009_add_x`) in the files the branch
# changed. Old names become placeholders first, so one rename can't feed the next.
# <base>'s migrations are left alone, and a name <base> also has stays as it is.
git -c core.quotepath=false ls-tree -r --name-only "$base" >"$tmp/tree" || die "can't list $base"
sed 's|.*/||; s|\..*||' "$tmp/tree" >"$tmp/basestems"
: >"$tmp/first"
: >"$tmp/second"
: >"$tmp/stems"
i=0
while IFS='	' read -r old new num; do
  i=$((i + 1))
  from=${old##*/}
  from=${from%%.*}
  to=${new##*/}
  to=${to%%.*}
  grep -qxF -- "$from" "$tmp/basestems" && continue
  grep -qxF -- "$from" "$tmp/stems" && continue
  printf '%s\n' "$from" >>"$tmp/stems"
  pattern=$(printf '%s' "$from" | sed 's/[][\.*^$|]/\\&/g')
  replacement=$(printf '%s' "$to" | sed 's/[\&|]/\\&/g')
  # A name ends where no letter, digit, `_` or `-` follows.
  printf 's|%s\\([^A-Za-z0-9_-]\\)|@renumber%s@\\1|g\ns|%s$|@renumber%s@|g\n' \
    "$pattern" "$i" "$pattern" "$i" >>"$tmp/first"
  printf 's|@renumber%s@|%s|g\n' "$i" "$replacement" >>"$tmp/second"
done <"$tmp/plan"

# Git Bash's sed drops the CR of a CRLF line unless told to read bytes; BSD sed has no -b.
bytes=
sed -b -e p </dev/null >/dev/null 2>&1 && bytes=-b

{
  changed AMT
  cut -f2 "$tmp/plan"
} | sort -u >"$tmp/files"
while IFS= read -r file; do
  [ -f "$file" ] && [ ! -L "$file" ] && [ -s "$tmp/stems" ] || continue
  if migration "$file" && grep -qxF -- "$file" "$tmp/tree"; then
    continue
  fi
  grep -qIF -f "$tmp/stems" -- "$file" || continue
  sed $bytes -f "$tmp/first" <"$file" | sed $bytes -f "$tmp/second" >"$tmp/content" || die "can't rewrite $file"
  cmp -s "$tmp/content" "$file" && continue
  cat "$tmp/content" >"$file" || die "can't write $file"
  git add -- "$file" || die "can't stage $file"
  echo "updated $file"
done <"$tmp/files"

# What names alone can't catch: lines the branch adds that mention an old number.
numbers=$(cut -f3 "$tmp/plan" | sort -u | tr '\n' ' ')
git -c core.quotepath=false diff --cached --no-renames -U0 "$base" |
  awk -v numbers="$numbers" '
    BEGIN { count = split(numbers, old, " ") }
    /^diff --git / { header = 1; next }
    header && /^\+\+\+ / { file = substr($0, 7); sub(/\t$/, "", file); next }
    /^@@ / { header = 0; split($3, at, ","); line = substr(at[1], 2) + 0; next }
    !header && /^\+/ {
      text = substr($0, 2)
      for (i = 1; i <= count; i++) {
        if (text ~ ("(^|[^0-9])" old[i] "([^0-9]|$)")) {
          print "check: " file ":" line ": " text
          break
        }
      }
      line++
    }'
exit 0
