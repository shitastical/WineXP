#!/usr/bin/env bash
# Style gate for WineXP — enforces the rules in docs/STYLE.md.
#
# Checks, in order:
#   1. Every function carries a `///` documentation block.
#   2. No line nests deeper than MAX_DEPTH four-space levels.
#
# Function length and branching complexity use the thresholds in clippy.toml,
# but those two lints are off in clippy's default groups, so they are measured
# explicitly (see docs/STYLE.md §10) rather than gated here.
#
# Exit status is 0 when the tree is clean, 1 when rules are violated.
# Run from the repository root: ./scripts/check-style.sh
set -Eeuo pipefail

MAX_DEPTH="${MAX_DEPTH:-4}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

failures=0
missing_docs=0
too_deep=0

report() {
    printf '%s\n' "$*"
}

# Finds functions without a doc block, plus over-indented lines.
scan_file() {
    awk -v file="$1" -v max_depth="$MAX_DEPTH" -v docs_ref="$2" -v depth_ref="$3" '
        function is_fn_start(line) {
            return line ~ /^[ \t]*((pub(\([^)]*\))?|async|const|unsafe|extern|default)[ \t]+)*fn[ \t]+[A-Za-z_]/
        }
        function fn_name(line) {
            if (match(line, /fn[ \t]+[A-Za-z_][A-Za-z0-9_]*/)) {
                return substr(line, RSTART + 3, RLENGTH - 3)
            }
            return "?"
        }
        function is_doc(line)   { return line ~ /^[ \t]*\/\/\// }
        function is_attr(line)  { return line ~ /^[ \t]*#\[/ || line ~ /^[ \t]*#!\[/ || line ~ /^[ \t]*\/\/!/ }
        # True when the lines above this function start with a doc comment,
        # allowing attributes between the doc block and the `fn` line.
        function has_docs(n,    i, seen_attr) {
            for (i = n - 1; i >= 1; i--) {
                if (is_attr(lines[i])) { seen_attr = 1; continue }
                return is_doc(lines[i])
            }
            return 0
        }
        {
            lines[NR] = $0
            if (is_fn_start($0)) {
                if (!has_docs(NR)) {
                    printf "%s:%d: missing /// doc block on %s\n", file, NR, fn_name($0)
                    docs_ref++
                }
            }
            # Structural nesting only: count a line when it opens a block
            # (`if`, `else`, `match`, loop, or a nested item), so wrapped
            # call arguments and struct literals are not mistaken for depth.
            if ($0 ~ /^[ \t]*(if|else|match|for|while|loop|fn|impl|struct|enum|trait)[ (]/) {
                match($0, /^[ \t]*/)
                depth = int(RLENGTH / 4)
                if (depth > max_depth) {
                    printf "%s:%d: block nesting depth %d exceeds %d — extract a function\n", file, NR, depth, max_depth
                    depth_ref++
                }
            }
        }
        END {
            printf "%d %d\n", docs_ref, depth_ref
        }
    ' "$1"
}

mapfile -t files < <(find src -name '*.rs' | sort)

# Pass 1: report. Pass 2: accumulate counts (the awk above prints totals last).
report "WineXP style check — max depth ${MAX_DEPTH}, docs required on every fn"
report ""

for file in "${files[@]}"; do
    out="$(scan_file "$file" 0 0)"
    totals="${out##*$'\n'}"
    findings="${out%$'\n'*}"
    if [ -n "$findings" ] && [ "$findings" != "$totals" ]; then
        printf '%s\n' "$findings"
    fi
    read -r d t <<<"$totals"
    missing_docs=$((missing_docs + d))
    too_deep=$((too_deep + t))
done

report ""
report "missing doc blocks: ${missing_docs}"
report "over-nested lines:  ${too_deep}"

(( missing_docs == 0 && too_deep == 0 )) || failures=1

if (( failures )); then
    report ""
    report "FAIL — see docs/STYLE.md for the rules and the fix expected of each finding."
    exit 1
fi

report ""
report "OK — style rules satisfied."
