# Changelog

Versions follow [Semantic Versioning](https://semver.org). Before 1.0, a minor
version may change the rules, the formatting or the configuration.

## 0.2.1 - 2026-12-28

- `unused-variable` no longer reports a variable that SQL reads as `:name` or
  `@name` when the SQL is elsewhere in the file (`$stmt execute`), or right after
  an escape such as `\n`.
- `plume format` keeps the script of an `after` also when `after cancel $x` may
  name it by an element of a list, and formatting a file with such a cancel no
  longer takes a time that grows with the square of its `after` scripts.

## 0.2.0 - 2026-12-28

- `plume check` prints each finding with its severity, its source line and a
  marker under the mistake. **A script that reads the default output must now
  pass `--format concise`**, which prints one line for each finding,
  `PATH:LINE:COL: SEVERITY: RULE MESSAGE`; the severity is new there too.
- `plume check --format github` prints annotations for a pull request.
- `plume check --explain-quiet` prints where a rule found something that it isn't
  sure of, and why.
- `misspelled-proc`, a new rule that is on in `standard`, warns of a call that is
  one slip away from a proc of the project. A `noqa` of `unknown-command` covers
  it, but `ignore = ["unknown-command"]` doesn't.
- `unknown-variable` finds more misspelled variables: `info exists` silences
  only the variables it tests, and a likely misspelling is a warning in procs
  whose variables plume can't all see.
- More misspelled variables are found at the top level of a script: names with
  short words (`$sdc_fil`, `$dbbu`), and files that have a `set $name $value`.
- `unknown-command` warns of a misspelled Tcl command after a `source` that plume
  can't follow, and reports `ste x 1` when the script uses `x`.
- `expr-syntax` reports a bare name in an expression (`if {x == 1}`), which Tcl
  always rejects.
- `expr-syntax` also reports `expr 1 +` without braces, and a string where an
  operator needs a number (`"a" + 1`).
- `command-args` checks regular expressions, the list of `lsort -integer`,
  misnomers of encodings (`utf8`) and misspelled options of `fconfigure`.
- `unknown-variable` compares `$::name`, and a `::name` that a command reads, with
  the globals that the file sets, and reports a local that is read after its
  `unset`, unless a command plume doesn't know may set it in between.
- `misspelled-proc` also warns after a `source` that plume can't follow, and of a
  call that is one slip away from a proc of any file of the project, whether or not
  plume can tell that the calling file loads it.
- A check of one file no longer reports calls of a command such as
  `msgcat::mcset` that another file of the project redefines and that may be loaded.
- The language server uses the cache of `cache = true`, and starts sooner with it.
- The unsafe fix of `unbraced-expr` leaves an expression alone that Tcl rejects with
  the braces too.
- `plume format` works on every core; `--jobs N` limits it.
- **`plume format` no longer makes a blank body empty.** It wrote `{}` for a
  constructor, a destructor or a `fileevent` script that held only a line break or
  spaces, which to Tcl deletes it. Such a body now keeps one space or line break.
- `plume format` and `plume check --fix` replace a file by a whole new one, so a
  full disk, a quota or a killed run no longer leaves half of it.
- `plume format` and `plume check --fix` no longer write through a link that they
  find in a directory, which may lead out of the project.
- A long line with many findings, and a long block of comments at the top of a
  file, no longer take a time that grows with its square.
- A proc with a computed body (`proc w {} $body`) may set variables of its
  caller, so its callers' variables are no longer reported.
- An `else` or `elseif` on a line of its own after an `if` is an error in
  `standard`.
- plume stops reading a file at a Ctrl-Z, as Tcl does, and `plume format` and
  `plume check --fix` keep what follows it as it is.
- `plume format` keeps the script of an `after` also when `after cancel $x` may
  name it by its text.
- `unused-variable` knows that SQL reads `:name` and `@name`.
- `redefined-builtin` leaves a global proc `next`, `nextto`, `self` or `my` alone.
- `plume check -` follows the `namespace path`s and imports of the text.

## 0.1.0 - 2026-12-27

The first version:

- `plume check` finds mistakes in Tcl 8.6 files and across a project, and fixes
  some of them.
- `plume format` formats Tcl files in one style.
- `plume server` brings both to an editor, with navigation, rename and completion.
- Static Linux binaries for `x86_64` and `aarch64`.
