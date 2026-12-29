# The workspace

`plume check` doesn't check a file on its own. It reads every Tcl file of
the project, follows `source` and `package require` from file to file and
into other repositories, and checks each file with what the files that load
it, and the files it loads, define: their procs, classes, objects and
global variables.

Five checks need more than one file:

- [`package-not-found`](rules.md#package-not-found): a `package require`
  that no package root answers;
- [`source-not-found`](rules.md#source-not-found): a `source` of a file
  that isn't there;
- [`command-before-require`](rules.md#command-before-require): a package's
  command called before the package is required;
- [`unknown-method`](rules.md#unknown-method): a TclOO method that the
  object's class doesn't have, or doesn't export;
- global-scope [`unknown-variable`](rules.md#unknown-variable) in files
  that other files load;

and it makes other rules see further: [`command-args`](rules.md#command-args)
checks calls of procs defined in other files and of methods and
constructors, and [`unknown-command`](rules.md#unknown-command) and
[`misspelled-proc`](rules.md#misspelled-proc) know the commands of the files and
packages a file loads. `misspelled-proc` also knows the names of the procs in every
other file of the project.

plume never runs the code it checks. Where it can't know a fact (a path
built at run time, code it can't read, a class it can't see whole), the
checks that need the fact stay quiet: see [When plume stays
quiet](#when-plume-stays-quiet).

- [The workspace root](#the-workspace-root)
- [The files plume reads](#the-files-plume-reads)
- [Finding packages](#finding-packages)
- [Following `source`](#following-source)
- [What each file sees](#what-each-file-sees)
- [Tool globals and `known-globals`](#tool-globals-and-known-globals)
- [When plume stays quiet](#when-plume-stays-quiet)

## The workspace root

The workspace root of a file is the directory of its project `plume.toml`
(the nearest one, see [Discovery](configuration.md#discovery)), or, with
no project config, the current directory. With `--config FILE`, the root
is the current directory. Checking files of several projects at once gives
several roots.

```text
repo/
  plume.toml          # makes repo/ the root, even if it is empty
  flow/run.tcl        # package require flowlib
  pkg/pkgIndex.tcl    # package ifneeded flowlib 2.1 ...
  scripts/setup.tcl
```

Here `plume check run.tcl`, run in `repo/flow`, still finds `flowlib` in
`repo/pkg`. Without `repo/plume.toml`, the root would be `repo/flow` and
`flowlib` would be `package-not-found`. Put a `plume.toml` at the top of
each repository, even an empty one.

With no project config, the root is wherever you run plume:
`plume check /abs/path/x.tcl` run from your home directory reads every
Tcl file under it.

## The files plume reads

- **The workspace:** every file under each root that `plume check` would
  check if you named the root: the [`extensions`](configuration.md#extensions)
  (`.tcl`, `.tm`, `.sdc`, `.upf` by default) and every `pkgIndex.tcl`,
  skipping hidden files and directories, the
  [`exclude`](configuration.md#exclude) patterns and what
  [`.gitignore`](configuration.md#respect-gitignore) ignores. Also the files named on
  the command line. plume reads all of them on every run, because whether
  *anything* sources a file is only known by reading every file: even
  `plume check one.tcl` reads every file under the root. It reports
  findings only in the files you check.
- **What it analyses:** reading a file is cheap, analysing it isn't.
  `plume check` analyses the files you name, every file that a file you
  check [sees](#what-each-file-sees), and every file that could load
  another: its text has `source`, `package`, `auto_path` or `tm::path`
  (not right after a `-`, so SDC's `-source` option doesn't count), or a
  backslash escape that could spell one of them, even in a comment. A file
  of procs or constraints with none of these that nothing you check loads
  is read and left there. Files are analysed on every core, at most
  16 MiB of text at once; `plume check --jobs N` uses N threads instead,
  for a shared compute host or a tight `ulimit -v`. [`plume server`](editor.md) analyses every
  file on its first check, since go to definition and symbols search them
  all, and after that only those whose text changed.
- **Other directories:** the [package roots](#finding-packages) and the
  files they `source`. plume reads them only when a `package require`
  needs them, and never reports findings in them.
- **Standard input:** with `--stdin-filename PATH`, the text from stdin
  takes the place of `PATH` in the workspace, so a script gets
  cross-file checks for text that isn't saved. Without it, stdin is
  checked on its own, and none of the checks above run. In
  [`plume server`](editor.md) the unsaved text of every open document
  takes the place of its file in the same way.

**Exclude run and output directories.** EDA repositories often keep tool
runs under the project (`runs/`, `work/`, `*.enc.dat/`), with generated
constraints and netlists (`.sdc`, `.upf`, written-out `.tcl`) that can be
tens of megabytes. plume reads them all on every run, and analyses those
a checked file sees and those that [could load another](#the-files-plume-reads):
a huge file of either kind costs its whole analysis in a check of one small
file, and `plume check .` analyses everything. List them in
[`exclude`](configuration.md#exclude) in the project `plume.toml`:

```toml
exclude = ["runs/", "work/", "*.enc.dat/", "outputs/"]
```

A file that a checked file sources by a static path is still found and
read when it is excluded (excluding a file only stops plume from walking
to it).

A file plume can't read counts as an empty file that exists: it is never
`source-not-found`, and it defines nothing. A directory plume can't list
may hold anything: a `source` below it is never `source-not-found`, and a
package root that can't be listed makes every lookup that nothing else
answers stay quiet.

### What a large project costs

`plume check` lints on every core and gives the same output whatever the
number of threads; `--jobs N` uses N. Each thread holds a file and its
analysis, so more threads take more memory, and each reserves address space:
under a tight `ulimit -v`, run with `--jobs 1`.

Two shapes are expensive, and plume doesn't work around them:

- **A huge file** that is checked, or that a checked file sees, costs its
  whole analysis, over 100 times its size in memory: a 6.4 MB `.sdc` takes
  5 s and 0.8 GB, a 27 MB one 23 s and 2.7 GB. `exclude` those you don't need.
- **A very deep TclOO superclass chain** costs more than its length: 500
  classes, each adding a method and created once, take 3 s, and 1,000 take
  23 s.

## Finding packages

For each `package require`, plume searches, in this order, and stops at
the first place that has a version that satisfies the requirement, so what
one require finds doesn't depend on the others:

1. **The workspace:** every `package ifneeded` in a workspace file (in
   practice, every `pkgIndex.tcl`, at any depth), and every Tcl module
   (`.tm`) under the root. Then the same among the files and directories
   that [`.gitignore`](configuration.md#respect-gitignore) ignores, which
   plume walks only for a package the workspace doesn't have, together with
   the static `auto_path` additions of the ignored `.tcl` files. A directory
   under a root that plume can't list may hold any package, so a package
   that isn't found then isn't `package-not-found`.
2. **The package path,** in this order:
   - the entries of `TCLLIBPATH`, read as a Tcl list
     (`TCLLIBPATH="/tools/tcl/lib {/home/me/my libs}"`), relative entries
     against the current directory;
   - the [`package-paths`](configuration.md#project-package-paths) of the
     configs of the roots and of the checked files;
   - every static `lappend auto_path DIR` and `tcl::tm::path add DIR` in a
     workspace file, as flow scripts extend the path that way:

     ```tcl
     lappend auto_path /tools/flowlib/lib
     lappend auto_path [file join [file dirname [info script]] .. .. vendor lib]
     ```

   As in Tcl, a directory `D` of the package path is searched for
   `D/pkgIndex.tcl` and `D/*/pkgIndex.tcl`, not deeper, and for modules.
   A `pkgIndex.tcl` read there may itself add directories to `auto_path`,
   as Debian's tcllib does (`lappend ::auto_path $dir`, with its packages
   one level further down, in `tcllib1.21/struct/pkgIndex.tcl`). As Tcl
   does, plume then searches those directories the same way, and the
   ones their own `pkgIndex.tcl` files add, until no new one appears. Each
   directory is searched once, only directories that exist are followed,
   and at most 64 are. A `pkgIndex.tcl` there that adds a directory plume
   can't compute (`lappend auto_path [file join $::env(HOME) lib]`, unless
   `[project.env]` gives `HOME`), or
   one past the limit, may add any package, so a package that isn't found
   isn't `package-not-found`.
3. **The interpreter's own `auto_path`,** for packages installed with Tcl,
   such as tcllib: plume runs the interpreter the
   [`tclsh`](configuration.md#project-tclsh) key names (`tclsh` on `PATH`
   by default) once per run, only when steps 1 and 2 don't find a
   package (in `plume server`, once for as long as it runs, except that an
   interpreter that failed is tried again, 30 seconds later at the
   soonest),
   gives it `puts $auto_path` on stdin, and searches the directories it
   prints. An interpreter that isn't there, fails, or takes more than two
   seconds, or prints more than 1 MiB, is skipped silently. It runs in
   the system temp directory, not the repository. `tclsh = ""` turns it
   off. A project `plume.toml` may name only `tclsh` or `tclshX.Y`
   (`tclsh8.6`), or an absolute path to one outside the project (such as
   `/opt/tcl/bin/tclsh8.6`), never a relative path, another command or a
   path inside the repository, so checking a repository you just cloned
   never runs a program from it or one it picks. That command is still looked up on your `PATH`, from the current
   directory: if your `PATH` has `.` or an empty entry in it, a `tclsh` in
   the current directory runs.

A `package require` anywhere plume reads, in a package file or a tried
require included, may start steps 2 and 3.

**Versions** follow Tcl's `package vsatisfies`: `package require foo 1.2`
accepts `1.2` up to, not including, `2`; `1.2-` any version from `1.2`;
`-exact` only that version. A package that exists without a version that
satisfies is reported with the versions found
(`package "foo" has no version that satisfies 2.0 (found 1.4)`, the
versions of every place searched), since Tcl fails there too. When several versions satisfy, plume doesn't guess which
one Tcl loads: it reads all of them, and a proc they define differently
isn't checked.

**Modules:** on the package path, `package require a::b` finds
`D/a/b-VERSION.tm` under a directory `D`, as in Tcl. In the workspace,
plume can't know which directory is the module root, so a file
`NAME-VERSION.tm` provides `NAME` and `DIR::NAME` for each directory
between it and the workspace root (`lib/util/str-1.2.tm` provides `str`,
`util::str` and `lib::util::str`).

**Packages that ship with Tcl** are always found, and plume knows their
commands: `Tcl`, `TclOO`, `http`, `msgcat`, `tcltest`, `platform`,
`platform::shell` and `opt`. **Extensions that ship with the Tcl
sources** are never `package-not-found` either, but plume has no
signatures for them, so requiring one makes the file's set of commands
unknown: `Tk`, `Thread`, `Itcl` (`itcl`), `sqlite3`, `tdbc` and every
`tdbc::*`, `Ttrace`, `registry` and `dde` (Windows only).

**Optional packages:** a `package require` that is tried is never
reported:

```tcl
if {[catch {package require registry}]} {set use_registry 0}
try {package require tbcload} on error {} {}
catch {namespace eval ns {package require nosuch}}
```

## Following `source`

plume follows a `source` when it can work out the path without running
anything:

- a literal path: `source /tools/flow/common.tcl`;
- one built from `[info script]`, `[file dirname …]`, `[file join …]`,
  `[file normalize …]` and `[list …]`:

  ```tcl
  source [file join [file dirname [info script]] util.tcl]
  ```

- in a `pkgIndex.tcl`, `$dir`, in the usual forms of `package ifneeded`:

  ```tcl
  package ifneeded flowlib 2.1 [list source [file join $dir main.tcl]]
  package ifneeded geom 1.0 "source [file join $dir a.tcl]; source [file join $dir b.tcl]"
  ```

  A braced script (`{source [file join $dir x.tcl]}`) isn't followed: Tcl
  runs it at the global level when the package is required, where `dir`
  is unset, so it fails in tclsh too;
- a variable set once, at the top level of the same file, to such a
  value, and read after that:

  ```tcl
  set here [file dirname [info script]]
  source [file join $here util.tcl]
  ```

In a proc body, `[info script]` is whatever file is being sourced when the
proc runs, so plume takes it to be the proc's own file: it follows the
`source`, but never reports the file missing. A path starting with `~`,
and every path word of a file that defines its own `file`, `list` or
`info` proc, count as computed.

**Relative paths** (`source scripts/setup.tcl`) are read by Tcl against
the current directory, which in an EDA flow is usually the run directory.
plume looks for the file next to the sourcing file, then under the
workspace root. If neither has it, plume stays quiet: no
`source-not-found`, and `unknown-command` keeps checking after it (but see
[code plume can't read](#code-plume-cant-read)).

**Environment variables:** plume never reads its own environment, since
findings must not depend on the machine. Give the values your flow is run
with in [`[project.env]`](configuration.md#projectenv), and plume follows a
path that uses them: `$::env(NAME)` anywhere, and `$env(NAME)` outside
procs and `namespace eval`:

```toml
[project.env]
SCRIPTS_DIR = "./scripts"
```

```tcl
source $::env(SCRIPTS_DIR)/util.tcl     ;# reads scripts/util.tcl
```

**Computed paths** (`source $f`, `source $::env(SETUP)` with no value given
for `SETUP`) aren't followed.

A file sourced several times, or a cycle of files that source each other,
is read once.

## What each file sees

A **root** is a file that no other file sources and that no package loads:
usually a flow script the tool runs (`innovus -init flow/run.tcl`). A
root sees what it loads.

A **file that other files load** is checked with everything that every
root that reaches it loads, through every chain: the procs, classes,
objects and globals of all those files, wherever they are in the load
order. A file `shared.tcl` that both `innovus/run.tcl` and `fc/run.tcl`
source sees both tools' files at once. Only `command-before-require` cares
about the order.

A **package's files** are reached through their `pkgIndex.tcl`. They see
the files of every root that requires the package, and the files the
package loads itself. A package that nothing in the workspace requires is
checked as if loaded into a fresh interpreter: a global it reads that its
own files don't set is reported.

Global and namespace code is checked for unknown variables only in files
that something loads. A root's global code isn't checked: the tool may set
any global before it runs the script. Every global a root reads without
setting is taken to be one the tool sets, so the files it loads may read
it too.

```tcl
# flow/run.tcl, run by the tool
puts "design $design_name"          ;# a tool global: not reported here
set run_dir [file join runs $design_name]
source scripts/setup.tcl

# scripts/setup.tcl
puts $run_dir                       ;# set by run.tcl
puts $design_name                   ;# read by run.tcl, so a tool global
puts $rundir                        ;# can't read "rundir": no such variable
```

A global counts as set when some file the checked file sees sets it at
the global level, in a namespace, through `global`, `upvar #0` or
`variable` in a proc, with a qualified name (`set ::cfg 1`), or through
`uplevel` or `upvar` into a caller. Tcl's own globals (`env`, `argv`,
`argv0`, `argc`, `auto_path`, `tcl_platform`, `errorInfo`, ...) and Tk's
(`tk_version`, ...) are always set.

## Tool globals and `known-globals`

EDA tools set globals of their own: `synopsys_program_name`,
`search_path`, `sh_product_version`, and the variables your launch
scripts set. When a root reads one, plume takes it as set for every file
the root loads. When only a sourced file reads it, plume reports it:

```tcl
# flow/run.tcl
source [file join [file dirname [info script]] procs.tcl]

# flow/procs.tcl
puts $synopsys_program_name     ;# can't read "synopsys_program_name": no such variable
```

List such globals in the project config, and plume treats them as always
set:

```toml
[project]
known-globals = ["synopsys_program_name", "search_path", "design_name"]
```

## When plume stays quiet

plume would rather miss a mistake than report working code. These are the
places where it stops checking, and what it stops. `plume check --explain-quiet`
prints [which of them silenced a rule](linter.md), and where.

### Paths and packages

- A relative `source` that neither the sourcing file's directory nor the
  workspace root has (it may be in the run directory), a computed one
  (`source $f`), and any `source` that may not run: tried
  (`catch {source local.tcl}`), conditional
  (`if {[file exists $f]} {source $f}`), in a proc body, or in a callback.
  None of these is `source-not-found`. The same goes for a missing file of
  a `package ifneeded` that is tried or conditional (a `pkgIndex.tcl`
  that guards an entry by platform).
- A tried `package require` (above), one whose name or version is
  computed, and any `package require` when some file the checked file
  sees adds to `auto_path` in a way plume can't read
  (`lappend auto_path $libdir`, `set auto_path [linsert $auto_path 0 …]`, or
  a relative static path): none is `package-not-found`.
- A `package require` of a package that some file the checked file sees
  provides itself with `package provide` (a library that `run.tcl`
  sources, then requires), in a version that satisfies the require or a
  computed one: once provided, Tcl's `package require` only returns the
  version. None is `package-not-found`, wherever the `source` is.
- A `package require` that finds a package plume can't read whole (an
  `ifneeded` script that calls a proc or runs computed code) is never
  `package-not-found`, but it counts as [code plume can't
  read](#code-plume-cant-read).

### Code plume can't read

Some code may define any proc, set any global or load any package. When
plume sees it, a few checks stop **for every file that sees it**, not just
the file it is in:

- a `source` that reaches no file: a computed path, or a relative or
  absolute one that isn't there;
- a `package require` of a computed name, of a missing package, of a
  package plume can't read whole, or of a known extension such as `Tk`;
- `load` and `auto_load`;
- `eval $script`, `uplevel #0 $script`, `namespace eval ns $body`,
  `after 0 $cmd`, `{*}$cmd`, `$cmd args`, `subst $text` and other code
  built at run time, outside a proc body;
- a method call outside a proc body (`$obj run …`). plume doesn't count
  one only when it can tell that the call runs a visible method body that
  sets globals only in ways it records, which needs all of these:
  - the receiver is typed (see [TclOO](#tcloo)), so not `$obj` that comes
    from a proc, and not `set die [Rect new die]` (below);
  - no other file, no proc's `global` or `upvar #0`, no qualified write and
    no other namespace body of the file may write the receiver variable,
    and the file isn't sourced from a proc body or a `namespace eval`;
  - the class is one plume sees whole, and no file plume sees has any of:
    a method with an `uplevel` or `upvar` into its caller (`uplevel 1
    $script`); a `forward`; an `oo::objdefine` or `oo::define … self`; an
    `uplevel` or `upvar` whose level isn't `1` or `#0` (`uplevel 2 $s` in
    a proc a method calls); `tailcall`, `coroutine` or `yieldto`; any
    `trace`, `rename`, `interp alias`, `namespace ensemble` or `namespace
    unknown`; `proc unknown`, or a proc or alias with a computed name; and,
    in a proc, method or lambda body, code plume can't read (`eval $s`,
    `uplevel 1 $body`, `{*}$cmd`, an untyped `$x m`).

  Each of these may make the call run code in the global frame that plume
  doesn't see. A typed call in a workspace free of all of them doesn't
  count.
- a call outside a proc body of a proc or method, in any file plume sees,
  that reaches into its caller's frame, since that frame is then the
  global or namespace one: a proc with `upvar 1 $name v` called with a
  computed name (`foreach {var val} $defaults {set_default $var $val}`),
  one with `uplevel 1 $script` or `uplevel 1 [list source $f]`
  (`source_if_exists $f`), and `obj m …`, `C new …`, `C create …` or
  `C m …` of a class or object whose methods or constructor may
  (`method m {s} {uplevel 1 $s}`, `self method load …`, an
  `oo::objdefine obj method …` or `mixin`). plume matches the proc or
  class by its last name component, and when some proc reaches two frames
  up (`uplevel 2 $s`), any such call counts.

An `uplevel` or `upvar` level is read as Tcl reads it, so `0x1`, `+1` and
`01` are `1`, and `#00` is `#0`.

A braced word passed to a command plume can't see into (a vendor or other
unknown command, a proc, `my eval`: `foreach_in_collection c $cells {...}`)
may be a script that runs, so plume counts what it would do: a call that
reaches into its caller's frame; any `source`, `package require`, `load` or
`auto_load`, even of a literal name, which plume doesn't follow from there;
code built at run time; a `global`, `variable`, `upvar` or qualified write,
which may define the variable; and a `proc`, `rename` or `interp alias`,
which may replace a command. None of it adds a sourced file, a required
package or a proc.

```tcl
# flow/run.tcl
source $env(FLOW_SETUP)        ;# may set any global
source scripts/setup.tcl

# scripts/setup.tcl
puts $rundir                   ;# not reported: FLOW_SETUP may set rundir
```

What stops:
- **global-scope `unknown-variable`** (but for its warnings about
  [misspelled names](#misspelled-names)), in every file that sees
  such code outside a proc body (a computed `source` or `eval` in a proc
  body runs in the proc's frame and doesn't count; an unreadable `package require`,
  `load` and `auto_load` count anywhere);
- **`command-before-require`**, for the calls after it in the same file,
  and in the files sourced after it;
- **`unknown-command`** (but for its warnings about
  [misspelled Tcl commands](#misspelled-names); those of
  [`misspelled-proc`](rules.md#misspelled-proc) stay too), for the rest of the
  file: a computed or missing `source`, `load`, `auto_load`, a `package require` plume can't follow
  (a missing package, a known extension such as `Thread`), a `namespace
  import` of commands plume has no procs for (`namespace import
  ::msgcat::mc`), an `interp alias` with a computed target; and for the
  whole file: `proc unknown`, `namespace unknown`, or a proc, `rename` or
  alias with a computed name. Any of these in another file the checked
  file sees stops it for the whole file. A `source` or `package require`
  that plume follows doesn't stop it, and neither does an unresolved
  relative `source`. Proc, method and lambda bodies above such code count as after
  it, since a body runs when it is called.

A file that is sourced from a proc body (`proc load {} {source x.tcl}`) or
inside `namespace eval` runs its top-level code in that proc's frame or
that namespace, so its global code isn't checked, nor that of the files
it sources.

### Misspelled names

Three rules warn of a name that is one slip away from another: a letter too many,
left out, or replaced, or two neighbours swapped. A tool may define a name that
looks like a slip, so each takes only a name that nobody can have meant.

**Variables,** in code whose variables plume can't all see
([`unknown-variable`](rules.md#unknown-variable)). All of these hold:

- the file writes the misspelled name once, comments and strings included,
  and no other file it sees sets, declares or reads it: a variable that a
  tool sets is normally used more than once;
- the read isn't in a `catch` or a `try` with an error handler, nor in the body
  of a `dict with`;
- the first letter is the same, and the slip isn't a digit, a letter's case, or
  an underscore that joins two words (`max_layer` and `maxlayer`);
- the word that differs (words are split at `_`, and at a capital after a small
  letter) doesn't look like a name of its own. These do: another ending
  (`corner` and `corners`, `place` and `placed`, `vdda` and `vddd`, `clk` and
  `clkp`), a single letter (`row_h` and `row_w`), a word or an abbreviation that
  scripts use (`stack` next to `slack`, `tech_def` next to `tech_lef`), another
  spelling (`color` and `colour`), and a word of another name in the file;
- the file sets the other name above it in the same scope, by a name written out,
  and as an array if the read is of an array. The command that reads the variable
  doesn't count: `set lib_file $libfile` gives a tool's variable another name;
- no text in the file goes with the name (`set clock_$x 1`). A `set $name $value`
  elsewhere doesn't matter;
- for global and namespace code, the file isn't sourced from a proc body; for a
  body, no file it sees has the name in an `uplevel`, `upvar` or `tailcall`.

Only the name of an array is compared, not its elements: `$cfg(efort)` next to
`set cfg(effort) high` isn't reported.

**Tcl commands** ([`unknown-command`](rules.md#unknown-command)). A name isn't
taken for a slip when it:

- has fewer than 4 characters, contains `::`, or starts with another letter
  than the command. `set` is too short as well, so `ste x 1` is reported only
  when the file writes `ste` once and another command of the same scope uses
  `x`;
- is the command with another end: `putsx`, `exec2` and `renames` are often
  helpers, or a tool's commands. A last letter that is left out or repeated
  (`regex`, `breakk`) is a slip;
- differs by letter case, a digit or an underscore (`forEach`, `up_date`);
- is a command of an EDA tool, Tk, Unix or a later Tcl, or a plain word
  (`edit`, `flash`, `chain`, `clone`, `upload`);
- is one that the file asks about with `info commands` or `info procs`;
- is close only to a command of a package.

**Procs of the project** ([`misspelled-proc`](rules.md#misspelled-proc)). All of
these hold:

- the file writes the name once, comments and strings included, and no other file
  it sees calls it;
- one word of it differs, by one letter, with the same first and last letter
  and at least 4 letters (`get_cell` and `get_cells`, or `write_sdc` and
  `write_sdf`, are two names);
- that word isn't one that scripts use, nor another spelling (`analyze` and
  `analyse`), nor in another name of the file;
- the right name, in its place, would run a proc that the file defines or sees, or
  it is the name of a proc of any other file below the same
  [project root](configuration.md#discovery). Of a file it doesn't
  see, plume knows only the names as they are written: `ns::lod` can mean
  `proc ns::load`, but no name can mean a `proc load` that comes after a
  `namespace eval`, unless it is `proc ::load`. And there the misspelled name must
  not be one that the project gives a proc, class or alias, in whatever namespace;
- the call isn't in the body of that proc, which may wrap it, nor in a `catch`.

### Procs

- A proc that two files the checked file sees define with different
  parameters isn't checked: either may be the one that runs. That keeps a
  file that two tools' flows share quiet:

  ```tcl
  # innovus/run.tcl
  proc report {stage} {...}
  source [file join [file dirname [info script]] .. shared.tcl]

  # fc/run.tcl
  proc report {stage detail} {...}
  source [file join [file dirname [info script]] .. shared.tcl]

  # shared.tcl
  report place          ;# not checked; each run.tcl's own calls are
  ```

- A proc of another file named like a Tcl command (`proc lsort {args}`)
  replaces it: calls of that name get neither `command-args` nor
  `abbreviated-name`.
- A name some file renames, aliases (`interp alias`), or creates as an
  object, class or ensemble isn't checked as a proc.
- A proc body that calls a proc which reaches into its caller's frame
  isn't checked for unknown or unused variables, wherever that proc is
  defined: `set_default $var $val` with `upvar 1 $var v` in a sourced file.
  The reach is followed through the procs and methods it calls, so
  `uplevel 2` in a helper or a method counts for the caller of the proc that
  calls it. `tailcall cmd` runs `cmd` in the caller's frame, so what `cmd`
  does there counts too, and so does an `eval` of anything but literal words
  (`eval $script`), which may hold an `uplevel`. For `$obj run` with an
  untyped `$obj`, plume takes the body to be reached when a visible class
  has a method `run` and, in its hierarchy, one that reaches its caller, by
  itself or through the procs and methods it calls; and the proc's own
  caller by the furthest reach of any visible method. `$class create name`
  counts when some visible constructor reaches its caller, unless `name` is
  an item type of a Tk canvas (`$canvas create line`). A call that reaches
  only by the names it is given counts when one of its arguments is computed.
- When the method is computed too (`$obj $method`, `{*}$call`), only the
  variables that a visible method sets in its caller under a literal name
  (`uplevel 1 {set v 1}`, `uplevel 1 [list set v $x]`, `upvar 1 v x`), itself
  or through a proc that does `uplevel 2`, are taken to be set. One that it
  sets under a computed name (`uplevel 1 [list set $n 1]`) is still reported.
- Three things a call may do aren't followed: a script argument that a
  method passes on to a proc which runs it (`method m {s} {run_in_caller
  $s}`), where the script itself holds an `uplevel`; a `tailcall $obj m` of
  a method that reaches two frames up; and a method or constructor whose body
  is a bare word (`method m {} helper`).
- Nor are a lambda in a method that calls a proc reaching several frames up,
  and a class definition script run through `namespace path ::oo`.
- A bundled command that some file of the workspace redefines isn't checked
  in a file that sees code plume can't read, which may have loaded that
  file: with a global `proc`, a `rename` or `interp alias` onto its name, or
  a `namespace import` of its name or, with `-force`, of a pattern that
  brings a proc of that name. The last four count in the file itself and in
  every file that sees it, too. A `rename` that puts the original back
  (`rename set _set; …; rename _set set`) isn't one. The scripts given to
  such a command are still read as code, since what stands in for `proc` or
  `if` runs them. A redefinition in a file outside the workspace that
  nothing plume follows reaches isn't seen, and the command is checked as
  Tcl's.
- Created and renamed commands are matched by their last name component:
  `C create ns::a` makes a proc `a` of any namespace unchecked. In the same
  way a proc of the file hides the bundled command of its name in every
  namespace of the file: with `proc x::set`, plume doesn't read `set` as
  Tcl's.
- `command-before-require` checks only calls that run once, while the
  file is sourced, before anything else could load the package: not proc
  bodies or callbacks, not inside `if`, `catch`, loops or `uplevel`, and
  not after any `package require` of the package (tried, in a proc, or
  computed), or a `source` or require whose files may load it. It never
  reports a package that ships with Tcl, or a known extension (the tool may load
  it first), or
  a proc that the file itself, or more than one package, defines.

### TclOO

plume checks a method call when it knows the object's class and sees the
class whole:

- `my m …` in a method, against the class and every subclass plume sees,
  so an abstract base class whose subclasses define the method is fine:

  ```tcl
  oo::class create Base {method run {} {my step}}
  oo::class create Place {superclass Base; method step {} {...}}
  ```

  A subclass in a repository plume doesn't read can't count: if `Base` is
  in your workspace but its only subclass isn't, `my step` is reported;
- `$o m …` when every write of `o` in its proc (or at the global level)
  is `set o [C new …]` or `set o [C create name …]` of one class, and no
  other file or proc writes a global `o`;
- `obj m …` after `C create obj …`;
- `C new …` and `C create name …` against the constructor, inherited if
  `C` has none of its own.

It stays quiet:

- for a class whose hierarchy it can't see whole: a superclass or mixin
  it can't find, a `deletemethod`, `renamemethod`, `filter`, a computed
  method name, class name or definition script, or a definition it can't
  read;
- for every class, when some file it sees has code plume can't read,
  which may add methods with `oo::define` from any frame: a `source` of a
  computed path or of a relative one found nowhere (`source $env(EXT)`,
  `source ext.tcl`), a script it can't read (`eval $s`,
  `uplevel #0 $s`, `{*}$cmd`), `load`, or a tried `package require` that
  finds nothing or a package it can't read whole. A plain `$x m` call
  doesn't count, and neither does a `source` or require that fails
  (reported as `source-not-found` or `package-not-found`);
- for a class with an `unknown` method; and the arity of a method that
  two definitions give different parameters isn't checked, nor that of such a
  constructor when one of them may not run (it is in an `if`, or in a proc);
- for a method whose `unexport` may not run, and for one that a file defines and
  another `unexport`s, since plume can't always tell which runs first;
- for `obj m …`, `C new …` and `C create …` when some file it sees has a
  proc, `rename` or `interp alias` that makes a command of that name;
- for those and `$o m …` when some file it sees makes a command under a
  computed name (`proc $name`, `rename hp $o`, `interp alias {} $o {} hp`,
  `D create $o`, `namespace ensemble create -command $o`), or has `proc unknown` or `namespace unknown`: the object's command may be
  another one by the time it is called;
- for `my m` and `$o m` when some file it sees runs `oo::objdefine` on an
  object (any instance may be that object, with methods of its own), for
  calls on that object, and for a class whose class object has methods of
  its own (`oo::define C self method new …`);
- for typed calls that a method which runs code in its caller's frame
  (`uplevel 1 $script`, `upvar 1 …`) may have retyped;
- for `$o` when a bare word passed to the class's constructor, or to an
  unknown command, has the same name (`set die [Rect new die]`): plume
  reads `Rect new` as a command it doesn't know, which may set a variable
  named by a bare word, so `$die` isn't typed and `$die m` isn't checked.
  At the global level, such an untyped call is also [code plume can't
  read](#code-plume-cant-read): one of them turns off global-scope
  `unknown-variable` for every file that sees it. Name the label
  differently (`set die [Rect new ${design}_die]`) to keep both checks;
- for `$o` when `o` comes from anywhere else (`set o [make_shape]`,
  a parameter, a `foreach` variable).

A method defined in another file than its class (`oo::define C method m
…`) sees the `variable` declarations of every file plume sees, and stays
quiet when one of them is computed (`oo::define $cls variable x`). A computed
command whose third word is a definition command or starts with one
(`$cmd Rect variable x`, `$cmd Rect {variable x}`) counts as an `oo::define`
of any class, and so do an `oo::define` in a script passed to a command plume
can't see into (`foreach_class c {oo::define $c variable x}`) and an `interp
alias`, `rename` or `namespace import` that gives `oo::define` another name.
Code plume can't read may declare variables of any class too, so the class variables of a file that sees such
code, or of a file checked on its own that has some or loads another file,
are taken as unknown: `unknown-variable` and `unused-variable` stay quiet in
its methods.

### Other interpreters

Code run in another interpreter (`interp eval kid {...}`) has procs and
globals of its own: plume checks it only for what the file alone can
tell, and leaves its procs, globals, sources and requires out of the
workspace. So a package that a script provides only there (`$ip eval {package
provide x::plugin 1}`) is `package-not-found` where this interpreter requires it.
