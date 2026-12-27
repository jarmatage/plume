# Tcl 8.6 library corpus

Tcl's own library sources, used by `tests/corpus.rs` and by the CLI test
`check_corpus_is_clean`: every file must parse with no errors, check clean,
and format idempotently without changing its non-whitespace content.

- Source: the Debian package `libtcl8.6` 8.6.14+dfsg-1build1 (Tcl 8.6.14),
  copied byte for byte from `/usr/share/tcltk/tcl8.6/`, keeping its layout.
- License: Tcl's license terms, in [`LICENSE`](LICENSE), from the package's
  `/usr/share/doc/tcl8.6/copyright`.

Never edit the copied Tcl files. A test failure on them is a bug in plume.
