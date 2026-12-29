#!/bin/sh
# Print the notes of a release: the body of its section in CHANGELOG.md, which
# starts with `## VERSION - DATE`. Fails if there is none, or if it is empty.
# Each item becomes one line, since GitHub shows every line break of a release's
# notes.
#
# Usage: scripts/release-notes.sh VERSION
set -eu
version=${1:-}
awk -v version="$version" '
    /^## / { found = version != "" && $2 == version && $3 == "-" && NF == 4; next }
    !found { next }
    /^  [^ ]/ && text != "" { sub(/^ +/, ""); text = text " " $0; next }
    { text = text "\n" $0 }
    END {
        gsub(/^\n+|\n+$/, "", text)
        if (text == "") exit 1
        print text
    }
' "$(dirname "$0")/../CHANGELOG.md" || {
    echo "CHANGELOG.md has no notes for version '$version'" >&2
    exit 1
}
