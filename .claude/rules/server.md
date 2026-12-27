---
paths:
  - "crates/plume/src/server/**"
  - "crates/plume/tests/server.rs"
---

# The language server

- The `Session`'s directory is the workspace folder, not the process's: every
  path handed to `collect_files`, `settings_for` and `build_workspace` must be
  absolute. A relative `PATH` entry is still read against the process's
  directory (opening a folder must not run its `tclsh`).
- `Settings::signatures` paths are `base.join(p)` and not normalized, so a `..`
  stays in them. Normalize (`normalize_path`) before comparing one with a path a
  client reports or putting it in a watch pattern.
- `Server::pass_due` is moved only by a document or folder change. A new
  notification that owes a check sets it only when none is owed, or a stream of
  them starves the check.
- An edit's pass must not walk the roots or replace the workspace:
  `collect_files` costs 84-237 ms and dropping a graph 45-65 ms, which alone
  break the 150 ms target. Keep it to `Workspace::update`.
- A rename must not trust the last pass: files on disk may have changed since,
  so `rename` runs `pass()` even when none is owed. Without it the edits land
  at old offsets.
- The idle read (`idle.rs`) compares only what was noted: a new read of a
  file in `Session` belongs in `Session::probes`, and a new question of the
  file system in `WorkspaceHost` in `host::Answers`, or a change to it is
  never found. Config changes, `tclsh` included (it is in `Shape`), reach the
  edited document at its next pass, and the others after the idle read.
- A `noqa` comment that silences a finding in the text as it is may not survive
  `plume format` (it splits `a; b` onto two lines and leaves the comment on the
  last). `plume-lint` cannot test that, since `plume-fmt` comes after it: the
  check is a `crates/plume/tests/server.rs` test.
- Unit tests of the private modules sit in `src/` and are named like
  `server::edits::tests::*`: `just test edits` runs them, `just test
  line_edits` matches no name and runs 0 tests.
- A request that reads the text as it is now, without the owed pass
  (completion, signature help), starts at `Server::current`.
