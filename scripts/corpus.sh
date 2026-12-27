#!/bin/sh
# Checks working open-source Tcl with the release build of plume and compares
# the findings in each tree with corpus/NAME.expected: exit 0 when they are the
# same, 1 with the differences when they aren't, 2 when a tree can't be
# compared. `scripts/corpus.sh NAME...` checks only those trees. Run it with
# `just corpus`, which builds the binary first. See corpus/README.md.
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
dir=$root/target/corpus
plume=${CARGO_TARGET_DIR:-$root/target}/release/plume

fail() {
    echo "corpus: $1" >&2
    exit 2
}

# Whether the file $1 has the sha256 $2.
pinned() {
    [ -f "$1" ] && printf '%s  %s\n' "$2" "$1" | sha256sum -c >/dev/null 2>&1
}

# Extracts the tarball at the URL $2 with the sha256 $3 into the empty
# directory $1, downloading it once.
tarball() {
    file=$dir/${2##*/}
    if ! pinned "$file" "$3"; then
        echo "corpus: downloading $2" >&2
        curl -fsSL -o "$file.part" "$2" || fail "can't download $2"
        pinned "$file.part" "$3" || fail "$2 doesn't have sha256 $3"
        mv "$file.part" "$file"
    fi
    tar -xzf "$file" -C "$1"
}

# Checks the commit $3 of the repository $2 out into the empty directory $1:
# the files that the sparse patterns in $4 name, one to a line.
checkout() {
    repo=$dir/$name.git
    if ! git --git-dir="$repo" cat-file -e "$3^{commit}" 2>/dev/null; then
        echo "corpus: fetching $2" >&2
        rm -rf "$repo"
        git init -q --bare "$repo"
        git --git-dir="$repo" remote add origin "$2"
        git --git-dir="$repo" config remote.origin.promisor true
        git --git-dir="$repo" config remote.origin.partialclonefilter blob:none
        git --git-dir="$repo" fetch -q --depth 1 --filter=blob:none origin "$3" ||
            fail "can't fetch $3 from $2"
    fi
    mkdir -p "$repo/info"
    printf '%s\n' "$4" >"$repo/info/sparse-checkout"
    rm -f "$repo/index"
    git --git-dir="$repo" --work-tree="$1" -c core.bare=false \
        -c core.sparseCheckout=true -c core.sparseCheckoutCone=false \
        -c advice.detachedHead=false checkout -q -f "$3" -- 2>"$dir/$name.err" ||
        fail "can't check $3 out: $(cat "$dir/$name.err")"
}

# Puts the tree $name into the empty directory $1 and sets $top, the directory
# in it that is checked.
fetch() {
    case $name in
    tcllib)
        tarball "$1" https://core.tcl-lang.org/tcllib/uv/tcllib-2.0.tar.gz \
            590263de0832ac801255501d003441a85fb180b8ba96265d50c4a9f92fde2534
        top=$1/tcllib-2.0/modules
        ;;
    tcltest)
        tarball "$1" https://prdownloads.sourceforge.net/tcl/tcl8.6.17-src.tar.gz \
            a3903371efcce8a405c5c245d029e9f6850258a60fa3761c4d58995610949b31
        top=$1/tcl8.6.17/tests
        ;;
    orfs)
        checkout "$1" https://github.com/The-OpenROAD-Project/OpenROAD-flow-scripts \
            4d6cab2e7afe6b3eeb96b0dc625e405772aa4a92 '/flow/scripts/
/flow/util/
/flow/platforms/**/*.tcl
/flow/platforms/**/*.sdc
/flow/designs/**/*.tcl
/flow/designs/**/*.sdc'
        top=$1/flow
        ;;
    openlane)
        checkout "$1" https://github.com/The-OpenROAD-Project/OpenLane \
            86f34b3484a1709e9058c6bfa4b1bc49aeae8335 '*.tcl
*.sdc
*.tm'
        top=$1
        ;;
    *) fail "no tree is named $name" ;;
    esac
}

# Checks the tree $name.
check() {
    tree=$dir/$name
    rm -rf "$tree" "$dir/$name.home"
    mkdir -p "$tree" "$dir/$name.home"
    fetch "$tree"

    # A config with a relative path is read where the tree is; nothing else of
    # the machine's configuration or package path takes part.
    status=0
    (
        cd "$top"
        unset TCLLIBPATH
        XDG_CONFIG_HOME=$dir/$name.home HOME=$dir/$name.home \
            "$plume" check --format concise --config "$root/corpus/$name.toml" .
    ) >"$dir/$name.out" || status=$?
    [ "$status" -le 1 ] || fail "$name: plume check failed"

    # One line per finding, without the summary line and without the directory
    # that a message may quote. A usage message can have several lines (every
    # finding starts with `./`); they are joined with a literal `\n`.
    sed -e '$d' -e "s|$top/||g" "$dir/$name.out" |
        awk '/^\.\//{ if (line != "") print line; line = $0; next }
             { line = line "\\n" $0 }
             END { if (line != "") print line }' >"$dir/$name.actual"

    # The expected list is grouped by reason, so both sides are sorted.
    sed -e '/^#/d' -e '/^$/d' "$root/corpus/$name.expected" |
        LC_ALL=C sort >"$dir/$name.expected.sorted"
    LC_ALL=C sort "$dir/$name.actual" >"$dir/$name.actual.sorted"
    if ! diff -u --label "corpus/$name.expected" --label "target/corpus/$name.actual" \
        "$dir/$name.expected.sorted" "$dir/$name.actual.sorted"; then
        echo "corpus: $name: the findings differ from corpus/$name.expected" >&2
        exit 1
    fi
    echo "corpus: $name: $(wc -l <"$dir/$name.actual.sorted" | tr -d ' ') findings, all expected"
}

[ $# -gt 0 ] || set -- tcllib orfs openlane tcltest
mkdir -p "$dir"

# The trees are checked side by side, and each says what it found in turn.
jobs=
for name; do
    (check) >"$dir/$name.log" 2>&1 &
    jobs="$jobs $name:$!"
done
result=0
for job in $jobs; do
    status=0
    wait "${job##*:}" || status=$?
    cat "$dir/${job%%:*}.log"
    [ "$status" -le "$result" ] || result=$status
done
exit "$result"
