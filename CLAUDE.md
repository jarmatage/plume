# plume

A Tcl 8.6 linter, formatter and language server, written in Rust.

## Layout

A Cargo workspace. Each crate depends only on crates listed before it:

- `crates/plume-syntax` - lossless parser (words, substitutions, expressions, lists) and the line index
- `crates/plume-signatures` - signature model, TOML loader, the bundled Tcl 8.6 data in `data/*.toml`, Rust handlers for irregular commands
- `crates/plume-analysis` - per-file model (scopes, variables, procs, TclOO), file summaries, and `workspace/` (package index, file graph, per-file context)
- `crates/plume-lint` - rule framework, `noqa`, one module per rule in `src/rules/`
- `crates/plume-config` - `plume.toml` discovery, parsing and merging
- `crates/plume-fmt` - the formatter
- `crates/plume` - the `plume` binary (`check`, `format`, `server`; the language server is `src/server/`); the only crate that touches the file system
- `crates/*/tests/` - integration tests (expect-test snapshots, proptest) and their fixtures in `tests/data/`
- `docs/` - user documentation: the linter, the formatter, rules, configuration, signature files, the workspace, the language server; `architecture.md` is for contributors
- `corpus/` - the expected findings on four pinned source trees that `just corpus` compares
- `.github/workflows/` - `ci.yml` runs the full gate on every push to a branch (Dependabot's excepted) and every pull request; `release.yml` builds the binaries (`just dist`) on a `release/` branch, and publishes them on a `v*` tag
- `fuzz/` - cargo-fuzz targets `parse`, `format` and `lint` (`just fuzz`)
- `scripts/` - the gate (`gate.py`), the corpus run, the licences of a release (`licences.py`), and `tclsh` scripts that regenerate signature test data and cut the fuzz seeds; `formatted-suite.py` runs tcllib's tests on formatted sources

## Commands

Use `just` (bare `just` lists the recipes).

- `just test -p plume-lint name_filter` - run the tests you are working on
- `just accept -p plume-fmt --test wrap` - rewrite the snapshots of some tests, inline ones and those in `tests/data/`; read every changed line afterwards
- `cargo add <crate>` - change dependencies (versions are pinned once in the root `[workspace.dependencies]`)

## Checks

Each check is a recipe. `scripts/gate.py` notes, for all worktrees, the content
a check passed on, and runs it again only when a file it reads has changed.
`just due` says which checks that is.

| When | What runs | Who runs it |
| --- | --- | --- |
| While you edit | `just test` for the tests in question | whoever edits |
| At each commit, and when a turn or a worktree subagent that changed files ends | the quick gate, `just verify`: `fmt` (it rewrites), `lint`, and `test` for the changed crates and those that depend on them | hooks |
| Once, before a branch is merged or pushed | the full gate, `just check`: the quick one, `doctest`, `docs`, `deny`, `fuzz-build`, `corpus` and `scaling` | the main agent |
| At each push to a branch, and for each pull request | the full gate, from scratch | CI |
| Before a release, and after a change to what `plume format` writes | `just formatted-suite` (about 4 minutes) | the main agent |
| After a change to what the fuzz targets call | `just fuzz <target>`, `just fuzz-small <target>` | the main agent |

- Don't run a gate or the whole suite to find out whether you are done. Commit
  or finish: a failure comes back to you.
- A subagent that changes code works in its own worktree, runs only the tests
  it is working on, and commits. It never runs `just check`.
- A subagent that reviews or explores runs no gate, only the tests that prove
  or disprove a finding.
- The main agent merges its subagents' branches and runs `just check` once,
  when all are in.
- A test that reads files outside its crate must be in `OUTSIDE` in
  `scripts/gate.py`, or it won't run when they change.
- Never share a target directory (`CARGO_TARGET_DIR`) between worktrees or
  clones: cargo takes the other's build for its own and tests the wrong code.

## Verification

- A behaviour change needs a test that fails before the change and passes
  after, in the owning crate's `tests/`.
- A false finding on working code is the worst outcome. A rule change needs
  negative tests as well as positive ones, and `clean.tcl`, the `clean/`
  workspace fixture and the corpus must stay free of findings.
- Check Tcl behaviour in `tclsh8.6` before writing a test row down; the tests
  themselves must not need a Tcl interpreter.
- Clippy runs with `-D warnings`, and every crate is held to the template's
  lints (`clippy::pedantic`, `missing_docs`, `unsafe_code = "forbid"`) through
  `[lints] workspace = true`. Do not add `#[allow(...)]` or `#[expect(...)]` to
  get green (`crates/plume/tests/template_gate.rs` counts them); if a lint is
  wrong for this project, configure it under `[workspace.lints]` with a reason.

## Gotchas

Those of one part of the code are in `.claude/rules/`, loaded when a file they
cover is read. Put a new one there unless it is needed before that.

- `just test name` filters test names, not test files: a file is run with
  `just test -p plume --test template_gate`. A filter that matches no test
  name runs 0 tests.
- Never edit a file under `crates/plume-fmt/tests/corpus/`: a finding there is
  a bug in plume.
- A comment gives its reason itself: planning notes (`.planning/`, ignored by
  git) aren't public, and `template_gate` fails on a cite of one.
- `.claude/settings.json` denies reading `target/`: extract the tcllib tarball
  somewhere else to read corpus files.
- A `\uXXXX` escape in a test row can be decoded as it is written, and the test
  still passes: check the bytes.
- A temp directory's path may hold a space, `#` or a quote: a test that puts
  one in a `file` URI or a shell script escapes it (`uri_of` in `server.rs`,
  `quoted` in `tests/common/mod.rs`).
- A quoted `'crates/*/src'` pathspec matches nothing in `git diff` or `git
  grep`, so a check built on it passes falsely: give `-- crates`.
- `/tmp` can be a small tmpfs, and once it is full other commands lose their
  output. Don't build a second clone there (set `CARGO_TARGET_DIR` to a
  directory on disk), and compare hashes of `check --mode strict --format json`
  on `scripts/large-tree.sh`'s trees, which runs to hundreds of MB.
- If peak memory goes up, measure again with `MIMALLOC_PURGE_DELAY=0`: if the
  rise is gone, it was the allocator holding on to freed memory, not live memory.
- If a random test (proptest) fails in the commit hook, run its input on the
  previous build before looking for the cause in your change: the bug may be an
  old one.
