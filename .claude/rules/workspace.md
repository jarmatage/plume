---
paths:
  - "crates/plume-analysis/src/summary/**"
  - "crates/plume-analysis/src/workspace/**"
  - "crates/plume-lint/tests/update.rs"
---

# Summaries and the workspace

- Work in `file_context` (`workspace/context/mod.rs`) is repeated for every
  checked file. What depends only on the visible files belongs in `Seen`
  (`seen.rs`), which files that see the same ones share; what depends on the
  file itself stays in `FileContext`. The corpus doesn't show the cost: time a
  tree where all files see each other, base and head alternating, at least
  four runs each (one binary has given 4.3 to 5.1 s).
- A new way for a file to load another in `summary/` must also be spelled by
  `may_link` (`workspace/defer.rs`), or `check` silently skips the file.
- After a change to `may_link` or `may_redefine` (`workspace/defer.rs`), compare
  `check .` of the build before and after on mutated copies of the test
  fixtures. A text they miss gets no summary, which gives false errors in the
  files that see it, and neither the generated trees nor the corpus shows one.
- A new linking fact in a `FileSummary` must be added to the in-place rule
  (`Graph::patch`, `moves()`), or the graph goes stale after an edit; only the
  proptest in `crates/plume-lint/tests/update.rs` catches it.
- A fact of a `FileContext` that depends on files the checked one doesn't see
  must be flagged in `Updated`, as `redefined` and `procs` are, or the server keeps stale
  findings in the other open documents until its idle pass.
- Commands inside an unknown command's braced argument are in
  `FileModel::possible_commands`, not `commands`. A new fact that makes plume
  stay quiet has to read both.
- `FileModel::events` has no name with `::`. Those that start with one
  (`set ::o 1`) are in `FileModel::qualified_events`; a relative `ns::x`, or a
  `::x` given to a command plume can't see into, makes no event at all.
- When moving analysis to other threads, measure peak memory as well as time:
  the binary's allocator is mimalloc, since glibc keeps what a thread frees for
  that thread.
- `cache = true` stores what `FileSummary` derives, keyed by `Source`
  (`workspace/host.rs`). A new input of `summarize` must go into `Source` and
  the key in `crates/plume/src/cache.rs`, or stale summaries are used.
- What counts as a redefined command (`summary/redefines.rs`) decides whether
  its arguments are read as code: too much, and true findings vanish with every
  test green. Run `just corpus` before trusting a change there.
- `check` has two ways to a context: `Workspace::context`, and `context_of` for a
  checked file that stands alone, which has no summary in the graph. A new fact of a
  `FileContext` has to be right in both; `ws_findings` in `plume-lint`'s tests builds
  each workspace both ways.
