# Changelog

Versions follow [Semantic Versioning](https://semver.org). Before 1.0, a minor
version may change the rules, the formatting or the configuration.

## 0.2.0 - 2026-12-27

- `plume check` prints each finding with its severity, its source line and a
  marker under the mistake. **A script that reads the default output must now
  pass `--format concise`**, which prints one line for each finding,
  `PATH:LINE:COL: SEVERITY: RULE MESSAGE`; the severity is new there too.
- `plume check --format github` prints annotations for a pull request.
- `misspelled-proc`, a new rule that is on in `standard`, warns of a call that is
  one slip away from a proc of the project. A `noqa` of `unknown-command` covers
  it, but `ignore = ["unknown-command"]` doesn't.
- `unknown-variable` finds more misspelled variables: `info exists` silences
  only the variables it tests, and a likely misspelling is a warning in procs
  whose variables plume can't all see.
- An `else` or `elseif` that starts a command is an error in `standard`.

## 0.1.0 - 2026-12-27

The first public version:

- `plume check` finds mistakes in Tcl 8.6 files and across a project, and fixes
  some of them.
- `plume format` formats Tcl files in one style.
- `plume server` brings both to an editor, with navigation, rename and completion.
- Static Linux binaries for `x86_64` and `aarch64`.
