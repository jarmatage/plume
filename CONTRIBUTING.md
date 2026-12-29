# Contributing

Bug reports, rule ideas and pull requests are welcome.

- **A finding on correct code** is the bug plume cares most about. Report it with
  the false positive form and the smallest script that shows it.
- **For a new rule or a larger change**, open an issue first, so that you don't
  build something that won't be merged.
- **Never paste confidential code**, such as vendor scripts or anything under an
  NDA, into an issue or a test. Reduce it to a neutral example.
- **Security problems** go through [SECURITY.md](SECURITY.md), not an issue.

## Setting up

Requires [rustup](https://rustup.rs) and [just](https://just.systems/); the
toolchain itself is pinned in `rust-toolchain.toml`. `just doctor` lists any
missing cargo tools with install commands.

```sh
just setup   # fetch dependencies, install git hooks
just test    # run the tests, or those you name
just check   # the full gate, before a branch is merged or pushed
just         # list every recipe
```

Each check is a recipe: `fmt`, `lint`, `test`, `doctest`, `docs`, `deny`,
`fuzz-build`, `corpus` and `scaling`. `just check` runs those that are due: it
remembers the content each one passed on, and runs it again when a file it
reads changes (`scripts/gate.py`). `just due` lists them. A commit runs the
quick ones, `fmt`, `lint` and the tests of the changed crates, and CI runs all
of them from scratch. The corpus needs the network the first time, and
`fuzz-build` a C++ compiler.

`just fuzz <parse|format|lint> [seconds]` runs a [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz)
target from `fuzz/`, for 30 minutes unless told otherwise, seeded with the test
fixtures. It runs on the pinned toolchain with `--sanitizer none`, so no
nightly is needed, and needs a C++ compiler for libFuzzer. A crash, an input
slower than 10 s or one using over 2 GiB stops the run and is written to
`fuzz/artifacts/`. `just fuzz-small <target> [seconds]` runs one without seeds on
inputs of at most 256 bytes, which finds small edge cases that a seeded run can
miss, and `just fuzz-all [seconds]` runs the three targets side by side on 12
cores.

| Task | Tool |
| --- | --- |
| Build and dependencies | cargo |
| Format and lint | rustfmt, clippy (warnings are errors) |
| Tests and coverage | cargo-nextest, cargo-llvm-cov |
| Fuzzing | cargo-fuzz |
| Dependency policy | cargo-deny |
| Docs | rustdoc |
| Git hooks | prek |

[docs/architecture.md](docs/architecture.md) explains how the code is organised.

## Pull requests

- `just check` must pass. CI runs it too.
- A change in behaviour needs a test that fails without it.
- A rule change needs tests of code it must stay quiet on, and an unchanged
  `just corpus` ([corpus/README.md](corpus/README.md)).
- Check what Tcl does in `tclsh8.6` before you write it into a test. The tests
  themselves must not need Tcl.
- Don't turn off a lint to get a green build.
- Don't copy code or data from GPL projects, such as Nagelfar.
- Add a line to the "Unreleased" section of [CHANGELOG.md](CHANGELOG.md) if users
  will notice the change.

## Claude Code

The repository carries Claude Code settings (`CLAUDE.md`, `.claude/`). You don't
need them. If you use them, start Claude Code in this directory: from a parent
directory, the hooks aren't found and every edit is blocked. AI-assisted changes
are held to the same standard as any others, and you answer for what you submit.

## Releasing

1. Set the version in `Cargo.toml` and date the section in `CHANGELOG.md`.
2. Push a `release/VERSION` branch, which builds and tries the binaries.
3. Merge its pull request once CI passes, and wait for CI to pass on `main`.
4. Push the tag `vVERSION`, which publishes the release.
