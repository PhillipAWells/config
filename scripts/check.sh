#!/bin/sh
# Repository checks, shared by CI, the release workflow and the pre-push hook.
# Managed by baseline: put project checks in scripts/check.project.sh.
set -eu

cd "$(dirname "$0")/.."

status=0
fail() {
  printf 'FAIL: %s\n' "$1" >&2
  status=1
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cr=$(printf '\r')

only=${BASELINE_CHECK_ONLY:-}
case "$only" in
  '' | node) ;;
  *) fail "unsupported BASELINE_CHECK_ONLY: $only" ;;
esac

# 1. Required files, without the placeholders of their seeds.
for f in README.md AGENTS.md CHANGELOG.md LICENSE; do
  [ -f "$f" ] || fail "missing required file: $f"
done

for f in README.md AGENTS.md; do
  [ -f "$f" ] || continue
  tr -d '\r' <"$f" |
    grep -E '^TODO: (description|installation steps|usage|one-line description)\.' >"$tmp/todo" || true
  while IFS= read -r line; do
    fail "unfilled placeholder: $f: $line"
  done <"$tmp/todo"
done

# 2. Lock verification. The hash is the Git blob ID of the content without CR.
verify_entry() {
  hash=$1 category=$2 path=$3

  if [ ! -f "$path" ]; then
    fail "missing shared file: $path"
    return
  fi

  tr -d '\r' <"$path" >"$tmp/content"

  if [ "$category" = block ]; then
    case "$path" in
      *.md) begin='<!-- >>> baseline -->' end='<!-- <<< baseline -->' ;;
      *) begin='# >>> baseline' end='# <<< baseline' ;;
    esac
    if ! awk -v b="$begin" -v e="$end" '
      $0 == b { begins++; first = NR }
      $0 == e { ends++; last = NR }
      END { exit !(begins == 1 && ends == 1 && first < last) }
    ' "$tmp/content"; then
      fail "bad baseline markers: $path"
      return
    fi
    awk -v b="$begin" -v e="$end" '$0==b{f=1} f{print} $0==e{f=0}' "$tmp/content" >"$tmp/block"
    mv "$tmp/block" "$tmp/content"
  fi

  actual=$(git hash-object --stdin <"$tmp/content")
  [ "$actual" = "$hash" ] || fail "modified shared file: $path"
}

# Prints the entries of a well-formed lock; fails for anything else.
parse_lock() {
  tr -d '\r' <baseline.lock | awk '
    function object_id(s) { return length(s) == 40 && s !~ /[^0-9a-f]/ }
    /^#/ || /^[ \t]*$/ { next }
    /^version v[0-9]+\.[0-9]+\.[0-9]+$/ { if (versions++ || entries) bad = 1; next }
    /^commit / && object_id(substr($0, 8)) { if (commits++ || entries) bad = 1; next }
    object_id(substr($0, 1, 40)) && substr($0, 41) ~ /^ (verbatim|block|template) ./ {
      entries++
      print
      next
    }
    { bad = 1 }
    END { exit (bad || versions != 1 || commits != 1 || !entries) }
  '
}

if [ -e .baseline.json ] && [ -e baseline.lock ]; then
  if parse_lock >"$tmp/entries"; then
    while IFS= read -r line; do
      rest=${line#* }
      verify_entry "${line%% *}" "${rest%% *}" "${rest#* }"
    done <"$tmp/entries"
  else
    fail "baseline.lock is malformed"
  fi
elif [ -e .baseline.json ] || [ -e baseline.lock ]; then
  fail ".baseline.json and baseline.lock must both exist"
fi

# 3. Agent instructions.
if [ -f AGENTS.md ]; then
  tr -d '\r' <AGENTS.md >"$tmp/agents"
  lines=$(($(awk 'END { print NR }' "$tmp/agents")))
  bytes=$(($(wc -c <"$tmp/agents")))
  if [ "$lines" -gt 150 ] || [ "$bytes" -gt 8192 ]; then
    fail "AGENTS.md exceeds 150 lines or 8192 bytes"
  fi

  # Agents treat `@path` as an import, except inside code.
  if ! awk '
    # Length of the run of character c that starts at position i of s.
    function run(s, i, c,    n) {
      while (substr(s, i + n, 1) == c) n++
      return n
    }
    # s with every inline code span replaced by a non-blank placeholder.
    function strip_spans(s,    out, i, j, n, m, c, found) {
      i = 1
      while (i <= length(s)) {
        c = substr(s, i, 1)
        if (c == "\\") {
          out = out substr(s, i, 2)
          i += 2
          continue
        }
        if (c != "`") {
          out = out c
          i++
          continue
        }
        n = run(s, i, "`")
        found = 0
        for (j = i + n; j <= length(s); j += m) {
          m = 1
          if (substr(s, j, 1) == "`") {
            m = run(s, j, "`")
            if (m == n) { found = 1; break }
          }
        }
        out = out (found ? "x" : substr(s, i, n))
        i = found ? j + n : i + n
      }
      return out
    }
    {
      text = $0
      sub(/^[ \t]+/, "", text)
      c = substr(text, 1, 1)
      n = (c == "`" || c == "~") ? run(text, 1, c) : 0
      rest = substr(text, n + 1)
      if (fence != "") {
        if (c == fence && n >= width && rest ~ /^[ \t]*$/) fence = ""
        next
      }
      if (n >= 3 && (c == "~" || index(rest, "`") == 0)) {
        fence = c
        width = n
        next
      }
      if (strip_spans($0) ~ /(^|[ \t])@/) found_import = 1
    }
    END { exit found_import }
  ' "$tmp/agents"; then
    fail "AGENTS.md must not use @ imports"
  fi
fi

[ ! -e .junie/AGENTS.md ] || fail ".junie/AGENTS.md shadows AGENTS.md"

# 4. Line endings and shell syntax of all files.
# .git is a directory in a clone and a file in a worktree. Without it (before
# `git init`) every file is checked, because ignore rules cannot be applied.
if [ -e .git ]; then
  git ls-files -z --cached --others --exclude-standard >"$tmp/raw"
  tr '\0' '\n' <"$tmp/raw" >"$tmp/list"
else
  find . -type f ! -path './.git/*' >"$tmp/list"
fi

# Files are passed to grep and awk in batches: one process per file is slow on
# Windows. The ./ prefix stops awk from reading a name as an assignment.
: >"$tmp/all"
: >"$tmp/other"
: >"$tmp/shells"
checked=0
while IFS= read -r f; do
  f=${f#./}
  # Tracked files deleted from the working tree are still listed.
  [ -f "$f" ] || continue
  checked=$((checked + 1))
  printf './%s\0' "$f" >>"$tmp/all"
  case "$f" in
    *.sh) printf './%s\n' "$f" >>"$tmp/shells" ;;
    *) printf './%s\0' "$f" >>"$tmp/other" ;;
  esac
done <"$tmp/list"

shells=0
if [ "$checked" -gt 0 ]; then
  # grep -I treats binary files as non-matching; they may contain CR bytes.
  # -U keeps the CR on Windows. grep exits non-zero when nothing matches.
  LC_ALL=C xargs -0 grep -IlU -e "$cr\$" <"$tmp/all" >"$tmp/crlf" || true
  while IFS= read -r f; do
    hint=
    case "$f" in
      */yarn.lock) hint=' (Yarn on Windows writes a new lockfile with CRLF; convert it to LF once)' ;;
    esac
    fail "CRLF line endings: ${f#./}$hint"
  done <"$tmp/crlf"

  if [ -s "$tmp/other" ]; then
    LC_ALL=C xargs -0 awk 'FNR == 1 {
      sub(/\r$/, "")
      if ($0 ~ /^#![ \t]*([^ \t]*\/)?(env[ \t]+)?sh([ \t]|$)/) print FILENAME
      nextfile
    }' <"$tmp/other" >>"$tmp/shells"
  fi

  while IFS= read -r f; do
    shells=$((shells + 1))
    sh -n "$f" || fail "shell syntax error: ${f#./}"
  done <"$tmp/shells"
else
  fail "no files were checked"
fi

# 5. Type and project checks.
[ "$status" -eq 0 ] || exit 1
printf 'OK: %s files checked, %s shell scripts parsed\n' "$checked" "$shells"

types='node rust project'
[ -z "$only" ] || types=$only
for type in $types; do
  if [ -f "scripts/check.$type.sh" ]; then
    sh "scripts/check.$type.sh"
  fi
done
