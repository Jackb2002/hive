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
# committed. <base>'s own migrations are never touched. A name that could mean more than one
# file (the same one in two folders that renumber differently, or one <base> also has) is not
# rewritten: its lines are listed for a person. Every new name must be free before anything
# moves, and if a step fails the renames and edits made so far are undone.
#
# Prints `renamed <old> -> <new>` per file, `updated <file>` per file with references, and
# `check: <file>:<line>: <text>` for added lines that still mention an old number (as written,
# or without its leading zeros), and for names it didn't rewrite: a person or agent has to look
# at those. A count the branch and <base> both changed the same way isn't an added line.
#
# Exit: 0 done (also when there was nothing to do); 1 with --check when a number is taken
# (prints `taken <file>`); 2 when it can't run.
#
# For bash 3.2 and later (macOS, Linux, Git Bash).
set -u
export LC_ALL=C
# Membership is tested with `case` on newline-delimited lists, not a grep per item: starting a
# process is slow on Windows.
nl=$'\n'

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

# Set while the worktree is half changed: leaving then puts it back.
unfinished=0

# Rewritten files get their old text back, then the renames are undone, last first. Only what
# this run changed is touched.
undo() {
  failed=0
  while IFS='	' read -r n file; do
    cmp -s "$tmp/saved.$n" "$file" && continue
    cat "$tmp/saved.$n" >"$file" && git add -- "$file" || failed=1
  done <"$tmp/saved"
  sed '1!G;h;$!d' "$tmp/moved" >"$tmp/back"
  while IFS='	' read -r from to; do
    git mv -- "$to" "$from" || failed=1
  done <"$tmp/back"
  if [ "$failed" = 0 ]; then
    echo "renumber-migrations: undid its changes" >&2
  else
    # Safe to reset: this only starts with no uncommitted changes to tracked files.
    echo "renumber-migrations: could not undo all its changes; run \`git reset --hard HEAD\` in $top" >&2
  fi
}
leave() {
  status=$?
  [ "$unfinished" = 1 ] && undo
  rm -rf "$tmp"
  exit "$status"
}
trap leave EXIT
trap 'exit 2' HUP INT TERM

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
  used=$nl$(<"$tmp/used")$nl
  gone=$nl$(<"$tmp/gone")$nl

  : >"$tmp/new"
  while IFS= read -r path; do
    migration "$path" && [ "$mdir" = "$folder" ] || continue
    n=$((10#$mnum))
    case $gone in
      *"$nl$n$nl"*)
        echo "check: $path: the branch also removes a migration numbered $mnum: not renumbered"
        continue
        ;;
    esac
    printf '%s\t%s\n' "$n" "$path" >>"$tmp/new"
  done <"$tmp/added"

  clash=0
  while IFS='	' read -r n path; do
    case $used in
      *"$nl$n$nl"*)
        clash=1
        [ "$check" = 1 ] && echo "taken $path"
        ;;
    esac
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
    printf -v number '%0*d' "${#mnum}" "$next"
    renamed=$folder/${number}_${mfile#*_}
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

# Every name it will use must be free, untracked files included, before anything moves. A name
# another renamed file has now is free by the second pass.
cut -f1 "$tmp/plan" >"$tmp/olds"
olds=$nl$(<"$tmp/olds")$nl
i=0
reused=0
while IFS='	' read -r old new num; do
  i=$((i + 1))
  case $olds in
    *"$nl$new$nl"*) reused=1 ;;
  esac
  for path in "$old.renumber-$i" "$new"; do
    case $olds in
      *"$nl$path$nl"*) continue ;;
    esac
    [ ! -e "$path" ] && [ ! -L "$path" ] || die "$path already exists: nothing renamed"
  done
done <"$tmp/plan"

# Two passes, so a new name may be another file's old one. A large branch where none is goes
# straight to the new names: half as many `git mv`.
: >"$tmp/moved"
: >"$tmp/saved"
unfinished=1
move() {
  git mv -- "$1" "$2" || die "can't rename $1 to $2"
  printf '%s\t%s\n' "$1" "$2" >>"$tmp/moved"
}
if [ "$reused" = 0 ] && [ "$i" -gt 20 ]; then
  while IFS='	' read -r old new num; do
    move "$old" "$new"
  done <"$tmp/plan"
else
  i=0
  while IFS='	' read -r old new num; do
    i=$((i + 1))
    move "$old" "$old.renumber-$i"
  done <"$tmp/plan"
  i=0
  while IFS='	' read -r old new num; do
    i=$((i + 1))
    move "$old.renumber-$i" "$new"
  done <"$tmp/plan"
fi

# References by name (`0009_add_x.sql`, or the stem `0009_add_x`) in the files the branch
# changed. <base>'s migrations are left alone.
git -c core.quotepath=false ls-tree -r --name-only "$base" >"$tmp/tree" || die "can't list $base"

# What each old name becomes (`pairs`), and the names that stay somewhere (`staying`): <base>'s,
# and the branch's migrations that keep theirs. A name with more than one answer is not
# rewritten (`unsure`). The sed programs put placeholders for the old names first, so one
# rename can't feed the next. A name starts and ends where no letter, digit, `_` or `-` is
# beside it; the loop catches two names one character apart. One awk pass, not a process per
# name, which adds up on Windows.
: >"$tmp/first"
: >"$tmp/second"
: >"$tmp/stems"
: >"$tmp/unsure"
while IFS= read -r path; do
  migration "$path" && printf '%s\n' "$path"
done <"$tmp/added" >"$tmp/branch"
awk -v out="$tmp" '
  function stem(path,  parts, n) {
    n = split(path, parts, "/")
    sub(/\..*/, "", parts[n])
    return parts[n]
  }
  function escape(text, special,  i, c, done) {
    done = ""
    for (i = 1; i <= length(text); i++) {
      c = substr(text, i, 1)
      if (index(special, c)) done = done "\\"
      done = done c
    }
    return done
  }
  FILENAME == ARGV[1] {
    split($0, f, "\t")
    renamed[f[1]] = 1
    from = stem(f[1]); to = stem(f[2])
    if (!(from in becomes)) { order[++count] = from; becomes[from] = to }
    else if (becomes[from] != to) unsure[from] = 1
    next
  }
  FILENAME == ARGV[2] { staying[stem($0)] = 1; next }
  !($0 in renamed) { staying[stem($0)] = 1 }
  END {
    first = out "/first"; second = out "/second"
    for (i = 1; i <= count; i++) {
      from = order[i]
      print from > (out "/stems")
      if (from in unsure || from in staying) { print from > (out "/unsure"); continue }
      p = escape(from, "[]\\.*^$|")
      mark = "@renumber" i "@"
      b = "[^A-Za-z0-9_-]"
      print "s|^" p "\\(" b "\\)|" mark "\\1|" > first
      print "s|^" p "$|" mark "|" > first
      print ":a" i > first
      print "s|\\(" b "\\)" p "\\(" b "\\)|\\1" mark "\\2|" > first
      print "t a" i > first
      print "s|\\(" b "\\)" p "$|\\1" mark "|" > first
      print "s|" mark "|" escape(becomes[from], "\\&|") "|g" > second
    }
  }' "$tmp/plan" "$tmp/tree" "$tmp/branch" || die "can't work out the names"

# Git Bash's sed drops the CR of a CRLF line unless told to read bytes; BSD sed has no -b.
bytes=
sed -b -e p </dev/null >/dev/null 2>&1 && bytes=-b

changed AMT >"$tmp/touched"
cut -f2 "$tmp/plan" >>"$tmp/touched"
sort -u "$tmp/touched" >"$tmp/files" || die "can't list the changed files"
: >"$tmp/updated"
: >"$tmp/checks"

# The changed files that mention an old name, in order: regular files, not <base>'s own
# migrations. One awk and a few greps over them all, not a process or two per file. The `./`
# keeps a name from being read as an option or as stdin.
awk 'NR == FNR { tree[$0] = 1; next } $0 in tree' "$tmp/tree" "$tmp/files" >"$tmp/shared" \
  || die "can't compare with $base"
shared=$nl$(<"$tmp/shared")$nl
: >"$tmp/holding"
look=()
length=0
search() {
  [ ${#look[@]} -gt 0 ] || return 0
  grep -lIF -f "$tmp/stems" -- "${look[@]}" >>"$tmp/holding"
  look=()
  length=0
}
while IFS= read -r file; do
  [ -f "$file" ] && [ ! -L "$file" ] || continue
  if migration "$file"; then
    case $shared in
      *"$nl$file$nl"*) continue ;;
    esac
  fi
  look[${#look[@]}]=./$file
  length=$((length + ${#file} + 3))
  # Short of every system's limit on a command line.
  [ "$length" -lt 6000 ] || search
done <"$tmp/files"
search

n=0
while IFS= read -r file; do
  file=${file#./}
  while IFS= read -r from; do
    pattern=$(printf '%s' "$from" | sed 's/[][\.*^$(){}?+|]/\\&/g')
    grep -nE -- "(^|[^A-Za-z0-9_-])$pattern([^A-Za-z0-9_-]|\$)" "$file" |
      while IFS= read -r hit; do
        printf 'check: %s:%s: %s\n' "$file" "${hit%%:*}" "${hit#*:}"
      done >>"$tmp/checks"
  done <"$tmp/unsure"
  [ -s "$tmp/first" ] || continue
  # Two steps, not a pipe: a pipe hides the first one failing, which would empty the file.
  sed $bytes -f "$tmp/first" <"$file" >"$tmp/marked" || die "can't rewrite $file"
  sed $bytes -f "$tmp/second" <"$tmp/marked" >"$tmp/content" || die "can't rewrite $file"
  [ -s "$tmp/content" ] || die "rewriting $file left it empty"
  cmp -s "$tmp/content" "$file" && continue
  n=$((n + 1))
  cp -- "$file" "$tmp/saved.$n" || die "can't keep a copy of $file"
  printf '%s\t%s\n' "$n" "$file" >>"$tmp/saved"
  cat "$tmp/content" >"$file" || die "can't write $file"
  git add -- "$file" || die "can't stage $file"
  printf 'updated %s\n' "$file" >>"$tmp/updated"
done <"$tmp/holding"
unfinished=0

while IFS='	' read -r old new num; do
  echo "renamed $old -> $new"
done <"$tmp/plan"
cat "$tmp/updated" "$tmp/checks"

# What names alone can't catch: lines the branch adds that mention an old number.
numbers=$(cut -f3 "$tmp/plan" | while IFS= read -r num; do
  printf '%s\n%s\n' "$num" "$((10#$num))"
done | sort -u | tr '\n' ' ')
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
