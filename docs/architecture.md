# Architecture

For contributors. plume is a Cargo workspace, and each crate depends only on
those above it in this list:

| Crate | What it does |
|---|---|
| `plume-syntax` | The lossless parser and the line index |
| `plume-signatures` | What plume knows of commands: the model, the TOML loader, the bundled Tcl 8.6 data (`data/*.toml`), and Rust handlers for irregular commands |
| `plume-analysis` | The model of one file (scopes, variables, procs, TclOO), and the workspace that connects files |
| `plume-lint` | The rules, one module each in `src/rules/`, and `noqa` |
| `plume-config` | `plume.toml`: discovery, parsing, merging |
| `plume-fmt` | The formatter |
| `plume` | The binary: `check`, `format`, and `server` in `src/server/` |

## How a check runs

1. **Parse.** Tcl has no fixed grammar: whether `{...}` is a script depends on the
   command. The parser asks the signatures, so parsing and signatures work
   together. The tree reproduces every byte of the file, and errors are collected,
   not raised.
2. **Analyze.** `analyze` builds a `FileModel`: each command with the signature it
   binds to, and the scopes, procs, classes and variable events.
3. **Summarize.** Each file of the project becomes a `FileSummary`: what it
   defines, sources, provides and requires. A check puts off the files whose text
   can't link others, and summarizes only those of them that a checked file sees.
   With `cache = true`, a summary comes from the disk if the file is what it was.
4. **Connect.** The `Workspace` follows `source` and `package require` between the
   summaries, and gives each file a `FileContext`: what it sees of the others. The
   names of all procs of the project come from the texts, which every build reads.
5. **Lint.** Each rule reads the model and the context; what several rules look for
   in the tree itself is found in one walk. `noqa` comments then drop findings.

The first two steps and the last work on one file. A checked file that stands alone
(it links nothing and no file reaches it) goes through them once, on one thread, and
makes its own summary and context. Any other is analyzed for its summary and again for
the lint, since its context needs all summaries first and keeping the models would take
too much memory; the build hands on the parses of the first few megabytes.

The language server uses the same steps, and updates the workspace in place after
an edit, so an editor and the command line agree.

## Principles

- **A false finding on working code is the worst outcome.** Where plume can't know
  a fact, such as a path built at run time, it abstains. Much of the analysis
  records what is *not* known; [the workspace](workspace.md#when-plume-stays-quiet)
  lists the cases.
- **A rule finds a mistake first, and asks last whether plume can be sure of it.**
  It makes a `Claim`, and only `plume-lint`'s `context/` knows what may cast doubt
  on one, so that `--explain-quiet` can give the reason.
- **`plume check` never runs the code it reads.** It only asks a Tcl interpreter
  for its package path.
- **Only the `plume` crate touches the file system.** The analysis goes through
  the `WorkspaceHost` trait, so the server can put unsaved text in place of a file.
- **The formatter changes only whitespace, line breaks, `;` and continuations** that
  separate commands and words. It checks its own output before writing it.

## Tests

- Integration tests are in each crate's `tests/`, with `expect-test` snapshots and
  `proptest`.
- `corpus/` holds the expected findings on four open-source trees (`just corpus`).
- `fuzz/` holds the `cargo-fuzz` targets (`just fuzz`).
- `crates/plume/tests/template_gate.rs` checks the repository itself: lints, file
  lengths and CI.
