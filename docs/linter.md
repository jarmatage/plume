# The linter

```sh
plume check [PATHS...] [--format text|concise|github|json]
            [--mode minimal|standard|strict] [--select RULES] [--ignore RULES]
            [--fix] [--unsafe-fixes] [--diff]
            [--config FILE] [--signatures FILE]... [--jobs N] [--force-exclude]
            [--no-cache] [--explain-quiet]
plume check - [--stdin-filename PATH]
```

Reports syntax errors, wrong arguments to known commands, unknown and unused
variables, unbraced expressions, risky `eval`, and more: see
[the rule catalog](rules.md) for every rule, what it reports, and when
it stays quiet. plume would rather miss a mistake than report correct code.

```text
flow/place.tcl:42:20: warning: unknown-variable can't read "cels": no such variable; did you mean "cells"?
   |
42 | set count [llength $cels]
   |                    ^^^^^
Found 1 problem in 1 file.
```

A control character in the line, other than a tab, is shown as `�`, and a line
over 160 characters is cut around the finding.

plume checks each file with the rest of its project. It reads every Tcl
file under the project root (the directory of the nearest `plume.toml`, or
the current directory), follows `source` and `package require` across files
and into other repositories (`pkgIndex.tcl` and Tcl modules found in the
project, on `TCLLIBPATH`, in the config's `package-paths`, or in the default
`auto_path` of `tclsh`), and checks calls of procs, methods and constructors
defined in other files, global variables that the scripts sourcing a file
should have set, and packages and sourced files that don't exist. See
[the workspace](workspace.md) for how it finds files and packages, and
where it stays quiet.

Exit code `0` means clean, `1` means problems were found, and `2` means an
error (a missing file, a bad config or signature file, invalid usage).

- **Fixing:** `plume check --fix` applies the [safe fixes](rules.md) to
  the files, and then reports what is left, as `plume check` would.
  `--unsafe-fixes` applies the others too, which can change what the code
  does, and `--diff` prints what would change and writes nothing. Trailing
  whitespace is left to `plume format`, unless `trailing-whitespace` is on.
  With `-`, the fixed text goes to stdout and the findings to stderr. A
  file with a syntax error, or that isn't UTF-8, isn't fixed, and neither is
  a finding that a `noqa` comment silences. A link to a file that plume finds in
  a directory is checked but not fixed, since it may lead out of the project;
  name it to fix the file it leads to.

- **Configuration:** a `plume.toml` in the project (the nearest one to each
  file wins) and an optional user config set the line length, the files to
  check, and the rules: see [configuration](configuration.md).
  `--config FILE` uses one config for every file.
- **Rules:** `--mode minimal|standard|strict` (or `mode` in the config)
  chooses how much is checked; the default is `standard`. `--select r1,r2`
  turns more rules on and `--ignore r1,r2` turns them off, replacing the
  config's lists. See [modes](rules.md#modes).
- **Threads:** files are checked on every core; `--jobs N` uses N threads. See
  [what a large project costs](workspace.md#what-a-large-project-costs).
- **Cache:** `cache = true` in the config keeps a summary of each file on
  disk, which makes checks of single files faster in projects with many Tcl
  packages; `--no-cache` leaves it out of one run. See
  [`cache`](configuration.md#cache).
- **Suppressing a finding:** a `;# noqa: rule-name` comment at the end of the
  line (`;# noqa` for every rule), or `# plume: noqa-file rule-name` for a
  whole file. `syntax-error` can't be suppressed. See
  [the rule catalog](rules.md#suppressing-findings).
- **One line for each finding:** `--format concise` prints
  `PATH:LINE:COL: SEVERITY: RULE MESSAGE`, for scripts and for editors that
  read a compiler's output, and the line that counts them. A line break in a
  message is written `\n`.
- **Why nothing was reported:** `--explain-quiet` prints, after the findings, one
  line for each place where a rule found something but isn't sure of it, with the
  reason:

  ```text
  flow/a.tcl:4:10: quiet: unknown-variable can't read "x": no such variable (line 3 runs a script that plume can't read)
  ```

  The line in the reason is one of the same file; a cause in another file is
  given without its place. Only what the mode would report is listed. It works
  with `--format text` and `concise`, and changes neither the findings nor the
  exit code. `package-not-found` and `source-not-found` can't be explained, and
  neither can the cases where a rule doesn't look for a mistake at all: those
  are in [the rule catalog](rules.md) and under [when plume stays
  quiet](workspace.md#when-plume-stays-quiet).
- **GitHub Actions:** `--format github` prints annotations, which GitHub shows
  at their lines in a pull request (ten errors and ten warnings of a step at
  most). In a workflow that has installed plume:

  ```yaml
  - uses: actions/checkout@v7
  - run: plume check --format github
  ```

- **JSON:** `--format json` prints each finding with its `path`, `range`,
  `rule`, `severity`, and `message`, and a `fix` when plume has a certain
  one: a `message`, its `applicability` (`safe` or `unsafe`) and the `edits`
  (each a `range` and its `replacement`) that resolve the finding.
