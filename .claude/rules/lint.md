---
paths:
  - "crates/plume-lint/**"
  - "corpus/**"
---

# Rules and the corpus

- Commands inside an unknown command's braced argument are in
  `FileModel::possible_commands`, not `commands`. A new fact that makes plume
  stay quiet has to read both.
- `FileModel::events` has no name with `::`. Those that start with one
  (`set ::o 1`) are in `FileModel::qualified_events`; a relative `ns::x`, or a
  `::x` given to a command plume can't see into, makes no event at all.
- The corpus runs in `standard` only. A new case where plume leaves a command
  unresolved on purpose also needs an `unknown-command` test, or `strict` may
  report it.
- `source b.tcl` (a relative literal) gives no `source-not-found`, since the
  file may be found against the cwd. A test that needs the finding writes
  `source [file join [file dirname [info script]] b.tcl]`.
- A fixture that must report class variable findings can't hold code plume
  can't read (`uplevel #0 $script`): it makes the file's class variables
  unknown, and those findings go.
- `tests/scaling.rs` bounds growth, not time: an input of size 4n may not take
  8 times as long as one of size n, so a constant-factor slowdown passes. Plain
  `cargo test` doesn't run each test alone as nextest does, which skews the
  ratio. Compare a before and an after timing only within the same session.
- Ask `role.is_data()`, not `== ArgType::Value`: a literal kind (`integer`,
  `choice`) is data too.
- A scan of all commands made for each finding is quadratic: gather it once, at
  its first use (`method_facts` in `context.rs`).
- Equal findings on the corpora and the generated trees don't show that a rule
  about names is unchanged: also compare the two builds (`scripts/compare.py`) on
  generated scripts, such as `set ::A 1; puts $::B` for names one slip apart.
- A `HashMap`'s order differs from run to run: never let it choose a finding or
  the words of a message. Use a `BTreeMap`, or sort.
