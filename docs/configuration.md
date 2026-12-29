# Configuration

plume reads its settings from `plume.toml` files. Every setting is optional,
and with no config at all plume uses the defaults given for each key under
[Keys](#keys): `line-length` 100, the four `extensions`, `mode` `standard`,
`respect-gitignore`, `tclsh` on `PATH`, no `cache`, and nothing for the other
keys.

A config that sets every key:

```toml
line-length = 100
exclude = ["build/", "gen/**"]
respect-gitignore = true
extensions = ["tcl", "tm", "sdc", "upf"]
mode = "standard"
cache = true
select = ["unknown-command"]
ignore = ["unused-variable"]
extend-ignore = ["missing-dollar"]

[per-file-ignores]
"tests/**" = ["unused-variable"]

[project]
signatures = ["sigs/innovus.toml"]
known-globals = ["design_name"]
package-paths = ["../deps"]
tclsh = "tclsh"

[project.env]
SCRIPTS_DIR = "./scripts"
```

An unknown key, rule name or mode is an error (exit code 2), with a suggestion
when one is close:

```
plume: error: /work/flow/plume.toml:1: unknown key "line-lenght" (did you mean "line-length"?)
```

A broken project config fails only the files it governs; plume still checks
or formats the others, and exits with code 2. A broken user config or
`--config` file governs every file, so it fails the whole run.

## Keys

### `line-length`

The longest line, in characters, that `plume format` leaves unbroken ([how it
wraps](formatter.md#long-lines)) and that the
[`line-length`](rules.md#line-length) rule, which is only in `strict`,
accepts.
An integer of at least 1; the default is 100.

```toml
line-length = 120
```

### `exclude`

Paths to skip when plume walks a directory, as gitignore-style patterns
relative to the project root (the directory of the project's `plume.toml`).
A pattern ending in `/` matches only directories, a pattern without a `/`
(other than a trailing one) matches at any depth, and one with a `/` is
anchored at the root. An excluded directory isn't entered. The default is
none.

```toml
exclude = ["build/", "gen/**", "*_old.tcl"]
```

Here `build/` skips every directory named `build`, `gen/**` skips
everything under `<root>/gen` (but not `<root>/x/gen`), and `*_old.tcl`
skips those files anywhere.

Files named on the command line are always checked, even when `exclude`
matches them, and so is a directory named on the command line, unless
[`--force-exclude`](#named-paths) is given. Hidden files
and directories (names starting with `.`) are always skipped when walking.

#### Named paths

A commit hook, or an editor or agent that formats each file it saves, names
the files itself. `--force-exclude`, for `plume check` and `plume format`,
makes `exclude` and [`.gitignore`](#respect-gitignore) count for them too:

```sh
plume format --force-exclude vendor/lib.tcl flow/place.tcl
```

- A path is left out, silently, when it or a directory it is in is excluded,
  as in a walk that starts at the project root, or at the current directory
  if that is further out. So a `vendor/` pattern covers a vendored project
  with a `plume.toml` of its own, but not when plume runs inside that project.
- Only these patterns count: a file whose extension isn't one of the
  [`extensions`](#extensions) is still read as Tcl when you name it.
- With `-`, it goes by `--stdin-filename`. A file that is left out has no
  findings, and `plume format -` prints it as it came.
- When a config on the way is broken, plume can't tell, so the file is left
  alone and the exit code is 2.

### `respect-gitignore`

Whether walking a directory skips what `.gitignore` ignores. The default is
`true`.

```toml
respect-gitignore = false
```

Only `.gitignore` files count, from the repository's top (the nearest
directory with a `.git`) down to the file, a deeper one winning; outside a
repository none do. git's global excludes and `.git/info/exclude` don't
count, so that CI and your machine check the same files. plume doesn't read
git's index: a tracked file that a pattern matches is skipped too.

As with `exclude`, a file named on the command line is checked (unless
[`--force-exclude`](#named-paths) is given), and below a
directory named there only patterns that match something inside it count.
An ignored file is still part of the workspace where something needs it: a
`source` that names it is followed, an ignored `pkgIndex.tcl` or Tcl module
still provides its package, and an ignored file that is open in an editor is
checked.

### `extensions`

The file extensions plume treats as Tcl when it walks a directory. A leading
dot is allowed. `pkgIndex.tcl` files are always included. The default is
`["tcl", "tm", "sdc", "upf"]`, and setting the key replaces it.

```toml
extensions = ["tcl", "tm", ".sdc", "upf", "inc"]
```

### `mode`

Which rules a check starts from: `"minimal"`, `"standard"` or `"strict"`.
The default is `"standard"`. [Modes](rules.md#modes) says what each holds,
and [the rule list](rules.md#the-list) gives each rule's mode. The formatter
doesn't read it.

```toml
mode = "minimal"
```

### `cache`

Whether `plume check` and the [language server](editor.md) keep what they learned
about each file on disk, for the next run. The default is `false`. `--no-cache`
turns it off for one check, whatever the configs say. `plume format` doesn't use
it.

```toml
cache = true
```

To check one file, plume reads the files of its workspace and sums up what
each defines, sources and provides. The cache keeps those summaries, never the
findings, which are the same with and without it. A checked file that no other
file reaches and that names none has no summary: checking it is all there is
to do.

- **When it helps:** checks of one or a few files, as commit hooks make them,
  in a project with many Tcl packages. In a tree with a copy of tcllib,
  checking one file takes about a sixth of the time. A check of the whole tree
  gains less, since every file is still linted. A flow with few packages and
  large constraint files or netlists hardly gains: its time goes into reading
  them, and plume always reads a file to see whether it changed. The language
  server gains the same at its start. The unsaved text of an open file is never
  kept.
- **Where it is:** in `$XDG_CACHE_HOME/plume`, or `~/.cache/plume` when
  `XDG_CACHE_HOME` is unset, empty or not an absolute path; one file for each
  [project root](#discovery), named after it (with no `plume.toml`, that is the
  directory you run plume in). Expect about 9 KB for each Tcl
  file of the size tcllib has.
- **What it holds:** the names, parameters and default values of procs and
  classes, the comments right above procs, names of variables, commands and
  packages, and absolute paths. It doesn't hold the source text, but treat it
  like the source if that is confidential. Only you can read it: the directory
  has mode 0700, its files 0600, and plume gives a directory that others can
  enter that mode.
- **When a summary is used:** when the file's text, the texts of the
  [signature files](#project-signatures), `[project.env]` and the `plume`
  program itself are what they were. Modification times of sources don't count.
  A checkout at another path starts anew.
- **What is removed:** a summary that wasn't used for 30 days, or whose file is
  gone, and the file of a project that wasn't checked for that long.
- **When something is wrong with it** (it is damaged, can't be written, or
  `plume` in the cache directory is a symlink), plume runs as if there were
  none, and says nothing. To delete it:

```sh
rm -r "${XDG_CACHE_HOME:-$HOME/.cache}/plume"
```

In a run with several [project roots](#discovery), the cache is used for those
whose own config turns it on. What a check of one of them reads elsewhere, such
as a package outside it or a project nested in it, is kept with it.

### `select`

Rules to turn on in addition to the mode's. See [the rule
list](rules.md#the-list). The default is none.

```toml
select = ["unknown-command", "possibly-unset-variable", "unused-parameter"]
```

### `ignore`

Rules to turn off. Ignoring wins over selecting. The default is none.
`syntax-error` can't be ignored: listing it here, in `extend-ignore` or in
`per-file-ignores` is a config error (exit code 2).

```toml
ignore = ["unused-variable", "eval-concat"]
```

### `extend-ignore`

More rules to turn off, added to `ignore` rather than replacing it (see
[Merging](#merging)). Use it in a project config to keep the user config's
`ignore` list. The default is none.

```toml
extend-ignore = ["missing-dollar"]
```

### `per-file-ignores`

Rules to turn off for some files. Each key is a glob relative to the project
root: `*` doesn't cross a `/`, `**` does, a leading `./` or `/` is dropped,
and a trailing `/` matches everything below that directory. A glob without a
`/` also matches the file name alone, at any depth. When several globs match
a file, all their rules are turned off. The default is none.

```toml
[per-file-ignores]
"tests/**" = ["unused-variable", "unknown-variable"]
"gen/" = ["unbraced-expr", "redundant-expr"]
"*_gen.tcl" = ["unbraced-expr"]
```

### `[project]` `signatures`

Extra [signature files](signatures.md) to load on top of the bundled ones,
relative to the config file. They describe vendor commands (Innovus, Fusion
Compiler) so that plume checks their arguments and the scripts they take.
`--signatures FILE` on the command line adds more after these. The default
is none.

```toml
[project]
signatures = ["sigs/innovus.toml", "sigs/team.toml"]
```

### `[project]` `known-globals`

Global variables that are always set, in addition to Tcl's own (`env`,
`argv`, `argc`, `argv0`, `auto_path`, `tcl_platform`, `errorInfo`, ...).
[`unknown-variable`](rules.md#unknown-variable) checks the global and
namespace code of every file that another file sources, and of package
files, against the globals the files it sees set (see
[the workspace](workspace.md#what-each-file-sees)). An EDA tool sets
globals of its own (`synopsys_program_name`, `search_path`, ...), and so
may the script that launches it: when only a sourced file reads one,
plume reports it. List those here. The default is none.

```toml
[project]
known-globals = ["synopsys_program_name", "search_path", "design_name"]
```

A global that the flow's root script itself reads without setting needs
no entry: plume takes it to be one the tool sets.

### `[project]` `package-paths`

Directories to search for packages, relative to the config file, as Tcl
searches `auto_path`: a `pkgIndex.tcl` in the directory or one level
below it, and Tcl modules (`.tm`). Use it for packages that live outside
the workspace, such as a vendor's or another team's repository checked out
beside yours. plume searches them after the workspace and `TCLLIBPATH`,
and before the directories the workspace adds with `lappend auto_path`
and the interpreter's own `auto_path` (see [finding
packages](workspace.md#finding-packages)). It reads their files only for
the packages your files require, and never reports findings in them. The
paths of every config that governs a checked file, or the workspace root,
are searched. The default is none.

```toml
[project]
package-paths = ["../deps", "/tools/tcl/lib"]
```

### `[project]` `tclsh`

The Tcl interpreter plume asks for its default `auto_path`, so that packages
installed with Tcl (tcllib, say) are found too. When a `package require`
isn't found in the workspace, `TCLLIBPATH`, `package-paths` or the
workspace's own `lappend auto_path` lines, plume runs this interpreter once,
with no arguments and in the system temp directory, gives it
`puts $auto_path` on stdin, and searches the directories it prints. plume
never runs the code it checks. An interpreter that isn't there, fails,
takes more than two seconds or prints more than 1 MiB is ignored, and
packages are searched without it.

A value without a `/` is a command looked up on `PATH`; `""` turns the
interpreter off. The default is `"tclsh"`. A command is found through your
own `PATH`, from the current directory, so if that has `.` or an empty
entry in it, a `tclsh` in the current directory runs.

Any command or path is accepted from the user config or a `--config` file;
a path is relative to that file (to the current directory for
`--config`). A project config, the `plume.toml` plume finds beside the
files, may only name `tclsh` or `tclshX.Y` (`tclsh`, `tclsh8.6`: `tclsh`
followed by digits and dots), looked up on `PATH`, or an absolute path
whose last component is such a name (`/opt/tcl/bin/tclsh8.6`) and that
isn't inside the directory of that `plume.toml` (symlinks are resolved
first: CI checkouts have predictable locations, so a repository could
otherwise name a `tclsh` it ships itself). So running `plume check` in a
repository you just cloned never runs a program that repository ships or
picks (`make`, say, would run its Makefile). Any other value there, a
relative path, another command, or an absolute path inside the project,
is ignored: no interpreter runs, and plume prints a warning such as

```text
plume: warning: /src/repo/plume.toml: project.tclsh is ignored: a project config may name only tclsh or tclshX.Y on PATH, or an absolute path to one outside the project
```

and carries on.

```toml
# In a project's plume.toml:
[project]
tclsh = "tclsh8.6"
```

```toml
# In ~/.config/plume/plume.toml, or a file given with --config:
[project]
tclsh = "/tools/vendor/bin/tclsh8.6"
```

### `[project.env]`

The values of environment variables, by name. With them plume follows a
`source` (and an `auto_path` addition or `package ifneeded`) whose path uses
`$::env(NAME)`, or `$env(NAME)` outside procs and `namespace eval` (see
[following `source`](workspace.md#following-source)). The default is none:
plume never reads its own environment, so a variable that isn't listed is
unknown.

```toml
[project.env]
SCRIPTS_DIR = "./scripts"     # a path, relative to this config file
PDK = "sky130A"               # used as written
```

A value that is `.` or `..`, or starts with `./` or `../`, is a path relative
to the config file. Any other value is used as written. Each name has one
value, which plume takes to hold in every file the config governs, whatever a
script sets `env(NAME)` to: leave out a variable that changes from run to run.

## Discovery

For each file, plume uses the **nearest** `plume.toml`: the one in the file's
directory, or else in the closest parent directory. Configs further up are
not merged in: the nearest one wins on its own. The directory of that config
is the **project root**, which `exclude` and `per-file-ignores` patterns are
relative to. With no project config, the root is the current directory.
`plume check` reads every Tcl file under it as the
[workspace](workspace.md#the-workspace-root).

A user config is read too, when it exists:

- `$XDG_CONFIG_HOME/plume/plume.toml`, or
- `~/.config/plume/plume.toml` when `XDG_CONFIG_HOME` is unset, empty, or
  not an absolute path.

It is the base under every project, which is how a team shares a baseline
across repositories.

`--config FILE` (on `plume check` and `plume format`) uses `FILE` for every
file instead of the nearest project config. The user config is still merged
under it.

## Merging

Settings combine in this order, each overriding the one before:

1. the defaults;
2. the user config;
3. the project config (or the `--config` file);
4. the command line (`--mode`, `--select`, `--ignore`, `--no-cache`).

Each key is taken whole from the last place that sets it: a project config
that sets `exclude` replaces the user's `exclude`, it doesn't add to it. The
exceptions:

- `ignore`: when the project config sets `ignore`, the result is its
  `ignore` plus its `extend-ignore`. Otherwise it is the user's `ignore`,
  plus the user's `extend-ignore`, plus the project's `extend-ignore`.
- `per-file-ignores` is replaced as a whole, like the other keys, but its
  rules are added to whatever `ignore` (or `--ignore`) gives.

For example, with this user config:

```toml
line-length = 80
ignore = ["dollar-in-name"]
```

and this project config:

```toml
extend-ignore = ["eval-concat"]
```

the project gets `line-length = 80` and ignores `dollar-in-name` and
`eval-concat`. Had the project set `ignore = ["eval-concat"]`, it would
ignore only `eval-concat`.

## Paths

- `signatures`, `package-paths`, a `[project.env]` value that starts with a
  `.` or `..` component, and a `tclsh` path (one with a `/`, which
  only the user config or `--config` may set) are relative to the directory
  of the config file that sets them.
- `exclude` and `per-file-ignores` patterns are relative to the project root,
  whichever file sets them: patterns from the user config apply to each
  project's own root.
- In a `--config` file, all of these are relative to the current directory
  instead (as in Ruff), wherever the file is.

## Command-line rules

`plume check --mode strict` replaces the configs' `mode`.

`plume check --select r1,r2` and `--ignore r1,r2` take comma-separated rule
names. When given, each replaces the `select` or `ignore` list the configs
give (`--ignore` also replaces `extend-ignore`'s contribution); the mode's
rules still apply underneath, and `per-file-ignores` still applies on top.

```sh
plume check --select unknown-command,unused-parameter flow/
plume check --ignore eval-concat .
plume check --select '' .        # drop the configs' select list
```

An unknown rule name or mode on the command line is an error (exit code 2).

## Standard input

`plume check -` and `plume format -` read the source from standard input.
`--stdin-filename PATH` names it: that path is used in messages, its
directory decides which `plume.toml` applies (relative to the current
directory), and `per-file-ignores` match it. Without it, the config is
looked up from the current directory and the name in messages is `-`.

```sh
plume check - --stdin-filename flow/place.tcl < flow/place.tcl
```
