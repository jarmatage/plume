# Developer commands. Each check is a recipe; `just verify`, the quick gate, and
# `just check`, the full one, run those that are due (scripts/gate.py).

default:
    @just --list

# Fetch dependencies and install the git hooks
setup:
    cargo fetch
    -git rev-parse --git-dir > /dev/null 2>&1 && prek install

# Report missing tools
doctor:
    @command -v cargo > /dev/null || echo "MISSING cargo: https://rustup.rs"
    @command -v cargo-nextest > /dev/null || echo "MISSING cargo-nextest: cargo install --locked cargo-nextest"
    @command -v cargo-llvm-cov > /dev/null || echo "MISSING cargo-llvm-cov: cargo install --locked cargo-llvm-cov"
    @command -v cargo-deny > /dev/null || echo "MISSING cargo-deny: cargo install --locked cargo-deny"
    @command -v cargo-fuzz > /dev/null || echo "MISSING cargo-fuzz: cargo install --locked cargo-fuzz"
    @command -v rust-analyzer > /dev/null || echo "MISSING rust-analyzer (language server): rustup component add rust-analyzer"
    @command -v python3 > /dev/null || echo "MISSING python3 (scripts/gate.py): from your system's packages"
    @command -v prek > /dev/null || echo "MISSING prek (git hooks): uv tool install prek, or cargo install --locked prek"

# Format
fmt:
    cargo fmt --all
    rustfmt --edition 2024 fuzz/fuzz_targets/*.rs

# Fail if anything is unformatted
fmt-check:
    cargo fmt --all --check
    rustfmt --edition 2024 --check fuzz/fuzz_targets/*.rs

# Lint with clippy; warnings are errors
lint:
    cargo clippy --all-targets --all-features -- -D warnings

# Run tests; arguments go to nextest (just test -p plume-lint name_filter)
[positional-arguments]
test *args:
    cargo nextest run --all-features "$@"

# Run the timing tests: time may not grow faster than the input
scaling:
    cargo nextest run --all-features -E 'binary(scaling)'

# Run the examples in the API documentation
doctest:
    cargo test --doc --all-features

# expect-test writes r#"..."# also where clippy wants r"...".
# Rewrite snapshots; arguments go to cargo test (just accept -p plume-fmt --test wrap)
[positional-arguments]
accept *args:
    UPDATE_EXPECT=1 cargo test --all-features "$@"
    @perl -0ne 'print "$ARGV\0" if /\[r#"[^"]*"#\]/' crates/*/tests/*.rs \
        | xargs -0r perl -0pi -e 's/\[r#("[^"]*")#\]/[r$1]/g'

# Run tests with a coverage report
cov:
    cargo llvm-cov nextest --all-features

# Check dependencies: advisories, licenses, duplicates, sources
deny:
    cargo deny check

# Build the API documentation into target/doc; warnings are errors
docs:
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features

# Build in release mode
build:
    cargo build --release

# Build a release archive into target/dist (needs musl-gcc; see scripts/dist.sh)
dist target="x86_64-unknown-linux-musl":
    sh scripts/dist.sh {{target}}

# Check open-source Tcl against the expected findings (see corpus/README.md)
corpus: build
    sh scripts/corpus.sh

# Print how many seeded typos plume catches (just typos --json slips.json)
[positional-arguments]
typos *args: build
    @sh scripts/corpus.sh orfs openlane >&2 || true
    @python3 scripts/typos.py "$@"

# By hand before a release, after a change to the formatter (needs tclsh8.6).
# Run tcllib's tests on formatted sources (just formatted-suite math)
[positional-arguments]
formatted-suite *args: build
    @sh scripts/corpus.sh tcllib >&2 || true
    @python3 scripts/formatted-suite.py "$@"

# Compile the fuzz targets (needs a C++ compiler for libFuzzer)
fuzz-build:
    cargo check --locked --manifest-path fuzz/Cargo.toml

# fuzz/corpus/<target> comes first: libFuzzer writes what it finds into the
# first directory, and fuzz/seeds only gives it inputs: the test data, cut into
# pieces no longer than -max_len, which libFuzzer would truncate.
# Fuzz parse, format or lint for some seconds (needs cargo-fuzz and tclsh)
fuzz target seconds="1800": _fuzz-seeds
    @just _fuzz {{target}} {{seconds}}

# Fuzz the three targets at the same time, on 12 cores
fuzz-all seconds="1800": _fuzz-seeds
    #!/bin/sh
    set -eu
    cargo fuzz build --sanitizer none
    mkdir -p fuzz/artifacts
    # sh lets a background job ignore Ctrl-C.
    trap 'trap - TERM; kill 0' INT TERM
    for target in parse format lint; do
        just _fuzz $target {{seconds}} > fuzz/artifacts/$target.log 2>&1 &
        eval "$target=\$!"
    done
    failed=
    for target in parse format lint; do
        eval "wait \$$target" || failed="$failed $target"
        echo "== $target (fuzz/artifacts/$target.log)"
        tail -n 3 fuzz/artifacts/$target.log
    done
    [ -z "$failed" ] || { echo "failed:$failed" >&2; exit 1; }

# Empties fuzz/seeds first, so only once for targets that run side by side.
_fuzz-seeds:
    tclsh8.6 scripts/fuzz-seeds.tcl fuzz/seeds 8192 \
        crates/plume-fmt/tests/corpus crates/plume-fmt/tests/data \
        crates/plume-syntax/tests/data crates/plume-signatures/tests/data \
        crates/plume-lint/tests/data crates/plume/tests/data

_fuzz target seconds:
    mkdir -p fuzz/corpus/{{target}}
    cargo fuzz run --sanitizer none {{target}} fuzz/corpus/{{target}} fuzz/seeds \
        -- -dict=fuzz/tcl.dict -max_len=8192 -timeout=10 -rss_limit_mb=2048 \
        -ignore_timeouts=0 -ignore_ooms=0 -fork=4 -max_total_time={{seconds}}

# Finds the small edge cases that the seeds of `fuzz`, large files, crowd out.
# Fuzz without seeds, on inputs of at most 256 bytes (needs cargo-fuzz)
fuzz-small target seconds="300":
    #!/bin/sh
    set -eu
    cargo fuzz build --sanitizer none {{target}}
    mkdir -p fuzz/artifacts/{{target}}
    corpus=$(mktemp -d)
    trap 'rm -rf "$corpus"' EXIT
    fuzz/target/*/release/{{target}} "$corpus" -dict=fuzz/tcl.dict -max_len=256 \
        -timeout=10 -rss_limit_mb=2048 -ignore_timeouts=0 -ignore_ooms=0 -fork=4 \
        -max_total_time={{seconds}} -artifact_prefix=fuzz/artifacts/{{target}}/

# The quick gate: format, lint and test what changed. Commits and Claude's hooks run it
[no-exit-message]
verify *args:
    @python3 scripts/gate.py quick {{args}}

# The full gate, for a branch before it is merged or pushed: every check that is due
[no-exit-message]
check *args:
    @python3 scripts/gate.py full {{args}}

# Say which checks are due
due:
    @python3 scripts/gate.py due
