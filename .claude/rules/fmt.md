---
paths:
  - "crates/plume-fmt/**"
---

# The formatter

- Where the formatter starts leaving something as written, `src/verify.rs`
  (`is_owned_trivia`) has to learn the same, or `verify::check` accepts changes
  to it.
- `src/kept.rs` says what is kept as written (`# plume-format off`, `after`
  scripts), for the printer and `verify.rs` both.
- Wrapping (`src/wrap.rs`) runs in rounds: lay out, find breaks in the long
  lines, put them into the text, lay out again. A break must be one that the
  layout keeps, or the rounds stop early. The levels it computes with are those
  the printer marks (`Printer::mark`), so a new kind of opener needs a mark.
- Find a node of a line with `covering_element` or `child_or_token_at_range`:
  rowan's `token_at_offset` goes through all children of the root.
- Never edit a file under `tests/corpus/`: a finding there is a bug in plume.
- A formatting is a `Formatted`: outside tests its text comes only from
  `verified()`, which asks `verify::meaning` (`template_gate` checks);
  `verify::check` adds line breaks and idempotence, which stop no user.
