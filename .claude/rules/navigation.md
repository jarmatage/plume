---
paths:
  - "crates/plume-analysis/src/{navigate,references,complete}/**"
  - "crates/plume-analysis/tests/{navigate,references,rename,complete}.rs"
  - "crates/plume/src/server/{navigation,references,completion}.rs"
---

# Navigation, references and completion

- A call of a bundled name can resolve to `Target::Proc` in the model: shadowing
  is by tail, so `proc a::puts` makes every `puts` of the file a proc call.
  Code that asks whether a call binds a signature asks the registry, not
  `target`.
- `my m` binds `m` as a subcommand of `my`, so in `navigate/mod.rs` the method
  lookup runs before the `Subcommand`-role branch; otherwise the word answers
  with `my`'s signature.
- A braced argument of a command plume can't see into is read as a script in
  the holder's scope. Code that resolves names there must skip what a `proc`,
  `uplevel`, `namespace` or `apply` inside it changes (`changes_scope`).
- `references/` finds uses by text and resolves each hit through
  `named_origin`. A new kind of name or use has to be taught to `named_origin`
  first, or the search reports it as unproven. For a method, an unnamed hit
  counts only when `may_be_method` says so.
- A link that a command of a possible script makes (`global g` in a
  `foreach_in_collection` body) is in `Binder::with_possible`, for navigation
  only; `Binder::new`, which the rules and `global_sites` read, has none.
- A hover or definition request reads every proc of every file the document
  sees (`ProcTable::of_file`, 0.4 s at 120k procs). Build such tables only for
  a word that needs them, and never per pass without a reason.
- `summarize` is quadratic in the distinct top-level globals of a file (3,000
  of them: 0.75 s). Don't call it per keystroke without checking that cost;
  completion does for a variable word.
- Completion reads the current text and the last pass's workspace, so the other
  files can be stale: a completion test that edits another file goes through
  `edited(..)` in `crates/plume-analysis/tests/complete.rs`.
- An empty script has no command to give its scope and namespace
  (`complete/mod.rs`'s `script_ctx`), and a proc's namespace is that of its
  qualified name, not of where `proc` ran.
