#!/usr/bin/env bash
# Validates and assembles changelog fragments in `changelog.d/` into `CHANGELOG.md`.
#
# Pull requests add one fragment file under `changelog.d/` instead of editing `CHANGELOG.md`
# directly, so parallel PRs don't conflict on the changelog. See `changelog.d/README.md` for
# the filename and Markdown format.
#
# Usage:
#   scripts/changelog.sh check
#   scripts/changelog.sh assemble [--dry-run]
set -euo pipefail

# Every syntax check is ASCII; C locale guarantees `[a-z]` stays strictly ASCII and deterministic
# sort order while passing UTF-8 fragment bytes through untouched.
export LC_ALL=C

cd "$(dirname "$0")/.."

FRAGMENT_DIR="changelog.d"
CHANGELOG="CHANGELOG.md"
NAME_REGEX='^[a-z0-9][a-z0-9_-]*\.(breaking|added|changed|fixed|build)\.md$'
TMP_DIR=""
ATOMIC_TMP=""

cleanup() {
  [ -n "$ATOMIC_TMP" ] && rm -f -- "$ATOMIC_TMP" || true
  [ -n "$TMP_DIR" ] && rm -rf -- "$TMP_DIR" || true
}

usage() {
  cat >&2 <<'EOF'
Usage:
  scripts/changelog.sh check
  scripts/changelog.sh assemble [--dry-run]
EOF
}

# Checks that CHANGELOG.md has one `## [Unreleased]` section and no duplicate `###` headings in it.
check_changelog_file() {
  if [ ! -r "$CHANGELOG" ]; then
    echo "changelog: can't read $CHANGELOG" >&2
    return 1
  fi

  awk '
    { sub(/\r$/, "") }
    {
      # Track fenced code blocks so `#` lines inside examples are not treated as headings.
      # Uses ` ```+ ` / `~~~+` rather than `{3,}` for mawk compatibility.
      if (!in_fence) {
        if (match($0, /^[[:space:]]*(```+|~~~+)/)) {
          marker = substr($0, RSTART, RLENGTH)
          gsub(/^[[:space:]]+/, "", marker)
          fc = substr(marker, 1, 1)
          rest = substr($0, RSTART + RLENGTH)
          if (!(fc == "`" && index(rest, "`") > 0)) {
            fence_char = fc
            fence_len = length(marker)
            in_fence = 1
            next
          }
        }
      } else {
        if (match($0, /^[[:space:]]*(```+|~~~+)[[:space:]]*$/)) {
          marker = $0
          gsub(/[[:space:]]/, "", marker)
          if (substr(marker, 1, 1) == fence_char && length(marker) >= fence_len) {
            in_fence = 0
          }
        }
        next
      }
    }
    /^## \[Unreleased\]$/ {
      unreleased_count++
      in_unreleased = (unreleased_count == 1)
      next
    }
    in_unreleased && /^## / {
      in_unreleased = 0
      next
    }
    in_unreleased && /^### / {
      if ($0 in seen) {
        printf "changelog: %s:%d: duplicate subsection heading `%s` under ## [Unreleased]\n", FILENAME, NR, $0 > "/dev/stderr"
        bad = 1
      }
      seen[$0] = 1
    }
    END {
      if (unreleased_count == 0) {
        printf "changelog: %s is missing `## [Unreleased]`\n", FILENAME > "/dev/stderr"
        bad = 1
      } else if (unreleased_count > 1) {
        printf "changelog: %s has %d `## [Unreleased]` headings; expected 1\n", FILENAME, unreleased_count > "/dev/stderr"
        bad = 1
      }
      exit bad ? 1 : 0
    }
  ' "$CHANGELOG"
}

# Validates one fragment file's Markdown structure.
check_fragment_content() {
  local path=$1
  awk '
    { sub(/\r$/, "") }
    {
      # Track CommonMark fenced code blocks (backticks or tildes, >= 3 chars).
      # Uses ` ```+ ` / `~~~+` rather than `{3,}` for mawk compatibility.
      if (!in_fence) {
        if (match($0, /^[[:space:]]*(```+|~~~+)/)) {
          marker = substr($0, RSTART, RLENGTH)
          gsub(/^[[:space:]]+/, "", marker)
          fc = substr(marker, 1, 1)
          rest = substr($0, RSTART + RLENGTH)
          # A backtick code fence info string cannot contain backticks; if it does, this line is
          # an inline code span, not a fenced block.
          if (!(fc == "`" && index(rest, "`") > 0)) {
            fence_char = fc
            fence_len = length(marker)
            if (!seen_nonblank) {
              printf "changelog: %s:%d: first non-blank line must start with `- `\n", FILENAME, NR > "/dev/stderr"
              bad = 1
              seen_nonblank = 1
            }
            if ($0 !~ /^[[:space:]]/) {
              printf "changelog: %s:%d: indent code fences inside a bullet item\n", FILENAME, NR > "/dev/stderr"
              bad = 1
            }
            in_fence = 1
            next
          }
        }
      } else {
        # In CommonMark, an unindented line inside a bullet exits the list item and could be
        # parsed as a top-level heading when assembled into CHANGELOG.md.
        if ($0 !~ /^[[:space:]]*$/ && $0 !~ /^[[:space:]]/) {
          printf "changelog: %s:%d: indent code block lines inside a bullet item\n", FILENAME, NR > "/dev/stderr"
          bad = 1
        }
        if (match($0, /^[[:space:]]*(```+|~~~+)[[:space:]]*$/)) {
          marker = $0
          gsub(/[[:space:]]/, "", marker)
          if (substr(marker, 1, 1) == fence_char && length(marker) >= fence_len) {
            in_fence = 0
          }
        }
        next
      }

      if ($0 ~ /^[[:space:]]*$/) {
        next
      }

      if (!seen_nonblank) {
        seen_nonblank = 1
        if ($0 ~ /^#/) {
          printf "changelog: %s:%d: Markdown headings are not allowed in fragments\n", FILENAME, NR > "/dev/stderr"
          bad = 1
        } else if ($0 !~ /^- [^[:space:]]/) {
          printf "changelog: %s:%d: first non-blank line must start with `- `\n", FILENAME, NR > "/dev/stderr"
          bad = 1
        }
        next
      }

      if ($0 ~ /^#/) {
        printf "changelog: %s:%d: Markdown headings are not allowed in fragments\n", FILENAME, NR > "/dev/stderr"
        bad = 1
      } else if ($0 ~ /^-[[:space:]]*$/) {
        printf "changelog: %s:%d: bullet item cannot be empty\n", FILENAME, NR > "/dev/stderr"
        bad = 1
      } else if ($0 !~ /^- [^[:space:]]/ && $0 !~ /^[[:space:]]/) {
        printf "changelog: %s:%d: continuation lines must be indented or start a new `- ` bullet\n", FILENAME, NR > "/dev/stderr"
        bad = 1
      }
    }
    END {
      if (!seen_nonblank) {
        printf "changelog: %s: fragment is empty\n", FILENAME > "/dev/stderr"
        bad = 1
      }
      if (in_fence) {
        printf "changelog: %s: unclosed code fence\n", FILENAME > "/dev/stderr"
        bad = 1
      }
      exit bad ? 1 : 0
    }
  ' "$path"
}

# Collects fragment paths into `FRAGMENTS` while checking every entry in `changelog.d/`.
check_all() {
  local ok=1
  FRAGMENTS=()

  if ! check_changelog_file; then
    ok=0
  fi

  if [ ! -d "$FRAGMENT_DIR" ]; then
    echo "changelog: missing $FRAGMENT_DIR/ directory" >&2
    return 1
  fi

  local prev_dotglob prev_nullglob
  prev_dotglob=$(shopt -p dotglob || true)
  prev_nullglob=$(shopt -p nullglob || true)
  shopt -s dotglob nullglob
  local entries=("$FRAGMENT_DIR"/*)
  eval "$prev_dotglob"
  eval "$prev_nullglob"

  if [ "${#entries[@]}" -gt 0 ]; then
    local path name
    for path in "${entries[@]}"; do
      name=${path#"$FRAGMENT_DIR"/}
      if [ "$name" = "README.md" ]; then
        continue
      fi
      if [ -L "$path" ] || [ ! -f "$path" ]; then
        echo "changelog: $path: must be a regular file, not a directory or symlink" >&2
        ok=0
        continue
      fi
      if [[ ! "$name" =~ $NAME_REGEX ]]; then
        echo "changelog: $path: name must match <slug>.<section>.md (lowercase [a-z0-9_-], section: breaking|added|changed|fixed|build)" >&2
        ok=0
        continue
      fi
      if ! check_fragment_content "$path"; then
        ok=0
        continue
      fi
      FRAGMENTS+=("$path")
    done
  fi

  [ "$ok" -eq 1 ]
}

# Prints a fragment with leading and trailing blank lines removed and LF line endings.
trim_fragment() {
  awk '
    { sub(/\r$/, ""); lines[NR] = $0 }
    END {
      start = 1
      while (start <= NR && lines[start] ~ /^[[:space:]]*$/) start++
      end = NR
      while (end >= start && lines[end] ~ /^[[:space:]]*$/) end--
      for (i = start; i <= end; i++) print lines[i]
    }
  ' "$1"
}

# Sorts fragment paths by descending leading issue number (if present), then ascending filename.
sort_fragments() {
  local path name
  for path in "$@"; do
    name=${path#"$FRAGMENT_DIR"/}
    printf '%s\n' "$name"
  done | awk '
    {
      if (match($0, /^[0-9]+/)) {
        printf "1 %s %s\n", substr($0, RSTART, RLENGTH), $0
      } else {
        printf "0 0 %s\n", $0
      }
    }
  ' | sort -k1,1nr -k2,2nr -k3,3 | awk -v dir="$FRAGMENT_DIR" '{ print dir "/" $3 }'
}

# Writes one sorted, trimmed fragment bundle per non-empty section into `$TMP_DIR/<section>.txt`.
stage_section_fragments() {
  local sec path name
  local -a sec_files sorted_files
  for sec in breaking added changed fixed build; do
    sec_files=()
    for path in "${FRAGMENTS[@]}"; do
      name=${path#"$FRAGMENT_DIR"/}
      case "$name" in
        *."$sec".md) sec_files+=("$path") ;;
      esac
    done
    if [ "${#sec_files[@]}" -eq 0 ]; then
      continue
    fi

    sorted_files=()
    while IFS= read -r path; do
      [ -n "$path" ] && sorted_files+=("$path")
    done < <(sort_fragments "${sec_files[@]}")

    local out="$TMP_DIR/$sec.txt"
    local first=1
    : > "$out"
    if [ "${#sorted_files[@]}" -gt 0 ]; then
      for path in "${sorted_files[@]}"; do
        # Breaking entries in CHANGELOG.md are separated by blank lines; other sections are tight.
        if [ "$first" -eq 0 ] && [ "$sec" = "breaking" ]; then
          printf '\n' >> "$out"
        fi
        trim_fragment "$path" >> "$out"
        first=0
      done
    fi
  done
}

# Splices staged section files into `CHANGELOG.md`'s `[Unreleased]` section and prints the result.
merge_changelog() {
  CHANGELOG_FRAG_BREAKING=$([ -f "$TMP_DIR/breaking.txt" ] && printf '%s' "$TMP_DIR/breaking.txt" || true) \
  CHANGELOG_FRAG_ADDED=$([ -f "$TMP_DIR/added.txt" ] && printf '%s' "$TMP_DIR/added.txt" || true) \
  CHANGELOG_FRAG_CHANGED=$([ -f "$TMP_DIR/changed.txt" ] && printf '%s' "$TMP_DIR/changed.txt" || true) \
  CHANGELOG_FRAG_FIXED=$([ -f "$TMP_DIR/fixed.txt" ] && printf '%s' "$TMP_DIR/fixed.txt" || true) \
  CHANGELOG_FRAG_BUILD=$([ -f "$TMP_DIR/build.txt" ] && printf '%s' "$TMP_DIR/build.txt" || true) \
  awk '
    function trim_range(arr, key, len, out,    s, e, i, n) {
      s = 1
      while (s <= len && arr[key, s] ~ /^[[:space:]]*$/) s++
      e = len
      while (e >= s && arr[key, e] ~ /^[[:space:]]*$/) e--
      n = 0
      for (i = s; i <= e; i++) {
        n++
        out[n] = arr[key, i]
      }
      return n
    }

    function read_frag(path, out,    line, n, rc) {
      n = 0
      if (path == "") return 0
      while ((rc = (getline line < path)) > 0) {
        sub(/\r$/, "", line)
        n++
        out[n] = line
      }
      close(path)
      if (rc < 0) {
        printf "changelog: failed to read %s\n", path > "/dev/stderr"
        exit 1
      }
      return n
    }

    function update_fence(line,    marker, fc, rest) {
      if (!in_fence) {
        if (match(line, /^[[:space:]]*(```+|~~~+)/)) {
          marker = substr(line, RSTART, RLENGTH)
          gsub(/^[[:space:]]+/, "", marker)
          fc = substr(marker, 1, 1)
          rest = substr(line, RSTART + RLENGTH)
          if (!(fc == "`" && index(rest, "`") > 0)) {
            fence_char = fc
            fence_len = length(marker)
            in_fence = 1
          }
        }
      } else if (match(line, /^[[:space:]]*(```+|~~~+)[[:space:]]*$/)) {
        marker = line
        gsub(/[[:space:]]/, "", marker)
        if (substr(marker, 1, 1) == fence_char && length(marker) >= fence_len) {
          in_fence = 0
        }
      }
    }

    BEGIN {
      phase = 0
      n_before = 0
      n_preamble = 0
      n_sec = 0
      n_after = 0
      cur_sec = ""
      in_fence = 0

      # Breaking changes uses blank lines between bullets; other subsections are tight lists.
      canon[1] = "### Breaking changes"; frag_env[1] = "CHANGELOG_FRAG_BREAKING"; loose[1] = 1
      canon[2] = "### Added";            frag_env[2] = "CHANGELOG_FRAG_ADDED";    loose[2] = 0
      canon[3] = "### Changed";          frag_env[3] = "CHANGELOG_FRAG_CHANGED";  loose[3] = 0
      canon[4] = "### Fixed";            frag_env[4] = "CHANGELOG_FRAG_FIXED";    loose[4] = 0
      canon[5] = "### Build";            frag_env[5] = "CHANGELOG_FRAG_BUILD";    loose[5] = 0
      for (k = 1; k <= 5; k++) {
        canon_rank[canon[k]] = k
      }
    }

    {
      sub(/\r$/, "")
      was_in_fence = in_fence
      update_fence($0)

      if (phase == 0) {
        before[++n_before] = $0
        if (!was_in_fence && !in_fence && $0 == "## [Unreleased]") {
          phase = 1
        }
        next
      }
      if (phase == 1) {
        if (!was_in_fence && !in_fence && $0 ~ /^## /) {
          phase = 2
          after[++n_after] = $0
          next
        }
        if (!was_in_fence && !in_fence && $0 ~ /^### /) {
          cur_sec = $0
          sec_order[++n_sec] = cur_sec
          sec_exists[cur_sec] = 1
          sec_len[cur_sec] = 0
          next
        }
        if (cur_sec == "") {
          preamble[++n_preamble] = $0
        } else {
          sec_lines[cur_sec, ++sec_len[cur_sec]] = $0
        }
        next
      }
      after[++n_after] = $0
    }

    END {
      p_start = 1
      while (p_start <= n_preamble && preamble[p_start] ~ /^[[:space:]]*$/) p_start++
      p_end = n_preamble
      while (p_end >= p_start && preamble[p_end] ~ /^[[:space:]]*$/) p_end--

      for (k = 1; k <= 5; k++) {
        heading = canon[k]
        path = ENVIRON[frag_env[k]]
        n_frag = read_frag(path, frag)
        if (n_frag == 0) continue

        if (sec_exists[heading]) {
          n_body = trim_range(sec_lines, heading, sec_len[heading], body)
          bullet_idx = 0
          for (i = 1; i <= n_body; i++) {
            if (body[i] ~ /^- /) {
              bullet_idx = i
              break
            }
          }

          n_new = 0
          if (bullet_idx > 0) {
            intro_end = bullet_idx - 1
            while (intro_end >= 1 && body[intro_end] ~ /^[[:space:]]*$/) intro_end--
            for (i = 1; i <= intro_end; i++) new_body[++n_new] = body[i]
            if (intro_end >= 1) new_body[++n_new] = ""

            for (i = 1; i <= n_frag; i++) new_body[++n_new] = frag[i]
            if (loose[k]) new_body[++n_new] = ""
            for (i = bullet_idx; i <= n_body; i++) new_body[++n_new] = body[i]
          } else {
            for (i = 1; i <= n_body; i++) new_body[++n_new] = body[i]
            if (n_body > 0) new_body[++n_new] = ""
            for (i = 1; i <= n_frag; i++) new_body[++n_new] = frag[i]
          }

          sec_len[heading] = n_new
          for (i = 1; i <= n_new; i++) sec_lines[heading, i] = new_body[i]
        } else {
          ins = n_sec + 1
          for (i = 1; i <= n_sec; i++) {
            if ((sec_order[i] in canon_rank) && canon_rank[sec_order[i]] > k) {
              ins = i
              break
            }
          }
          for (i = n_sec; i >= ins; i--) {
            sec_order[i + 1] = sec_order[i]
          }
          sec_order[ins] = heading
          n_sec++
          sec_exists[heading] = 1
          sec_len[heading] = n_frag
          for (i = 1; i <= n_frag; i++) sec_lines[heading, i] = frag[i]
        }
      }

      for (i = 1; i <= n_before; i++) print before[i]

      if (p_start <= p_end) {
        print ""
        for (i = p_start; i <= p_end; i++) print preamble[i]
      }

      for (s = 1; s <= n_sec; s++) {
        heading = sec_order[s]
        print ""
        print heading
        n_body = trim_range(sec_lines, heading, sec_len[heading], body)
        if (n_body > 0) {
          print ""
          for (i = 1; i <= n_body; i++) print body[i]
        }
      }

      if (n_after > 0) {
        print ""
        for (i = 1; i <= n_after; i++) print after[i]
      }
    }
  ' "$CHANGELOG"
}

assemble_fragments() {
  local dry_run=0
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --dry-run) dry_run=1 ;;
      *)
        echo "changelog: unknown option: $1" >&2
        usage
        exit 2
        ;;
    esac
    shift
  done

  check_all

  if [ "${#FRAGMENTS[@]}" -eq 0 ]; then
    echo "changelog: no fragments to assemble"
    return 0
  fi

  trap cleanup EXIT
  TMP_DIR=$(mktemp -d)

  stage_section_fragments
  merge_changelog > "$TMP_DIR/CHANGELOG.md"

  if [ "$dry_run" -eq 1 ]; then
    cat "$TMP_DIR/CHANGELOG.md"
    return 0
  fi

  ATOMIC_TMP=$(mktemp "${CHANGELOG}.XXXXXX")
  cp -- "$TMP_DIR/CHANGELOG.md" "$ATOMIC_TMP"
  chmod 0644 "$ATOMIC_TMP"
  mv -f -- "$ATOMIC_TMP" "$CHANGELOG"
  ATOMIC_TMP=""

  rm -- "${FRAGMENTS[@]}"
  echo "changelog: assembled ${#FRAGMENTS[@]} fragment(s) into $CHANGELOG"
}

case "${1-}" in
  check)
    if [ "$#" -ne 1 ]; then
      usage
      exit 2
    fi
    check_all
    echo "changelog: ok (${#FRAGMENTS[@]} fragment(s))"
    ;;
  assemble)
    shift
    assemble_fragments "$@"
    ;;
  *)
    usage
    exit 2
    ;;
esac
