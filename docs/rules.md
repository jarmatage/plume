# Rules

`plume check` runs the rules below. Each has a severity, a mode, and
sometimes a fix:

- **error**: the code fails, or would fail, when Tcl runs it.
- **warning**: the code runs, but probably not as meant, or it is hard to
  check.
- **Fix**: `--format json` includes a `fix` (text edits) for some findings.
  A fix is offered only when it is certain to do what the finding says.
  That can change what the code does: the `$` that `missing-dollar` adds
  is the point of its fix, and [`unbraced-expr`](#unbraced-expr) says when
  bracing changes a result. Each fix says which it is: a **safe** one keeps
  the result of the code, an **unsafe** one (`missing-dollar`,
  `unbraced-expr`, and `redundant-expr` around anything but an operator) may
  change it. In a file that calls `after cancel {script}`, which finds the
  script by its text, a fix inside a script given to `after` is unsafe too.
  [`plume check --fix`](linter.md) applies the safe fixes,
  and `--unsafe-fixes` the others too; [the language
  server](editor.md#quick-fixes) offers each one as a quick fix.

## Modes

The mode says which rules a check starts from. Set it with `mode` in
[`plume.toml`](configuration.md#mode), or with `plume check --mode`. Each
mode has every rule of the one before it.

- `minimal`: the mistakes that fail when Tcl runs the code. It has the errors
  of `proc-params` and `unknown-variable`, and not their warnings.
- `standard`, the default: those, and the rules worth following in any
  script. It has the errors of `unknown-command`, and not its warnings.
- `strict`: every rule, with those that report style (`trailing-whitespace`
  and `line-length` among them: `plume format` takes care of both), or code
  that is often right as it is.

A rule's mode in the table below is the first that turns it on. `select`
turns on a rule of a later mode, and `ignore` turns one off.

## Code that never runs

An arm of `if` that a literal condition rules out never runs: `if 0 { ... }`,
`if {false} { ... }`, and every `elseif` and `else` after `if 1`. No rule
reports anything between its braces, not even a syntax error, and nothing in
it counts as defining, setting, requiring or sourcing anything. The
substitutions of a word that isn't braced still happen, so `if 0 "puts $x"`
reads `x`. A computed condition such as `{1 == 2}` is not folded.

`plume format` formats such an arm like any other, and leaves one that
doesn't parse as it is.

## Rules and the workspace

`plume check` reads the whole [workspace](workspace.md): it follows
`source` and `package require` across files and repositories. Four rules
need it (`package-not-found`, `source-not-found`, `command-before-require`
and `unknown-method`), and `command-args`, `abbreviated-name`,
`unknown-command`, `unknown-variable` and `unused-variable` use it to see
procs, classes and globals of other files. A file checked on its own
(stdin without `--stdin-filename`) gets only what the file itself shows.

plume would rather miss a mistake than report correct code. When a rule can't
be sure, it stays quiet. Each rule below says when it does that ("Stays
quiet").

## The list

| Rule | Severity | Mode | Fix |
|---|---|---|---|
| [`syntax-error`](#syntax-error) | error | minimal, can't be turned off | |
| [`brace-in-comment`](#brace-in-comment) | warning | standard | |
| [`comment-continuation`](#comment-continuation) | warning | standard | |
| [`misplaced-comment`](#misplaced-comment) | warning | standard | |
| [`unopened-quote`](#unopened-quote) | warning | standard | |
| [`trailing-whitespace`](#trailing-whitespace) | warning | strict | yes |
| [`line-length`](#line-length) | warning | strict | |
| [`command-args`](#command-args) | error | minimal | |
| [`abbreviated-name`](#abbreviated-name) | warning | strict | yes |
| [`unknown-command`](#unknown-command) | warning (some errors) | strict (errors: standard) | |
| [`misspelled-proc`](#misspelled-proc) | warning | standard | |
| [`redefined-builtin`](#redefined-builtin) | warning | standard | |
| [`proc-redefined`](#proc-redefined) | warning | standard | |
| [`dynamic-code`](#dynamic-code) | warning | strict | |
| [`unbraced-body`](#unbraced-body) | warning | standard | |
| [`eval-concat`](#eval-concat) | warning | standard | |
| [`unbraced-expr`](#unbraced-expr) | warning | standard | when safe |
| [`redundant-expr`](#redundant-expr) | warning | standard | when safe |
| [`expr-syntax`](#expr-syntax) | error | minimal | |
| [`string-compare-op`](#string-compare-op) | warning | strict | |
| [`suspicious-switch`](#suspicious-switch) | warning | standard | |
| [`unknown-variable`](#unknown-variable) | error (some warnings) | standard (errors: minimal) | |
| [`possibly-unset-variable`](#possibly-unset-variable) | warning | strict | |
| [`unused-variable`](#unused-variable) | warning | standard | |
| [`unused-parameter`](#unused-parameter) | warning | strict | |
| [`missing-dollar`](#missing-dollar) | warning | standard | yes |
| [`dollar-in-name`](#dollar-in-name) | warning | standard | |
| [`array-scalar-mismatch`](#array-scalar-mismatch) | error | minimal | |
| [`proc-params`](#proc-params) | warning (some errors) | standard (errors: minimal) | |
| [`package-not-found`](#package-not-found) | warning | minimal | |
| [`source-not-found`](#source-not-found) | warning | minimal | |
| [`command-before-require`](#command-before-require) | warning | minimal | |
| [`unknown-method`](#unknown-method) | warning | minimal | |

## Suppressing findings

A comment can turn findings off, as in Ruff:

```tcl
set x [expr $a + 1] ;# noqa: unbraced-expr
set y [expr $b + 1] ;# noqa: unbraced-expr, line-length
set z [expr $c + 1] ;# noqa
```

- `# noqa: rule-a, rule-b` turns off those rules on the comment's own line.
  `# noqa` with no rules turns off every rule on that line. Case doesn't
  matter, and the directive may follow other text in the comment
  (`;# slow on purpose # noqa: unbraced-expr`).
- When the comment ends a command that is continued with `\` over several
  lines, it covers all of them:

  ```tcl
  report_timing -max_paths 10 \
      -nworst 1 ;# noqa: line-length
  ```

- `# plume: noqa-file rule-a rule-b` anywhere in a file turns those rules off
  for the whole file (commas or spaces between names). `# plume: noqa-file`
  with no rules turns every rule off for the file.
- Only real comments count. `noqa` inside a string or braced data does
  nothing. A braced argument of a command plume can't see into (a vendor
  command without a signature, or a proc of the file) may be a script, so
  a comment in it counts as in normal code:

  ```tcl
  foreach_in_collection c $cells {
      puts "[get_object_name $c] [get_attribute $c ref_name] ..." ;# noqa: line-length
  }
  ```
- In an editor, [the language server](editor.md#quick-fixes) offers to add
  the comment for a finding, where it is certain to work.
- Unknown rule names in a directive are ignored.
- `syntax-error` can't be suppressed. Listing it in `ignore`,
  `extend-ignore`, `per-file-ignores` or `--ignore` is a config error
  (exit code 2).

To turn rules off for a whole project or directory, use `ignore` and
`per-file-ignores` in [`plume.toml`](configuration.md).

## `syntax-error`

**Severity:** error. **Mode:** minimal; it can't be ignored or suppressed
(naming it in `ignore` is a config error, exit code 2).

Reports a script Tcl can't parse: an unclosed brace, quote, or bracket,
extra characters after a close brace or quote, a missing `}` in `${…}`, or an
unbalanced close brace. It looks inside the bodies of every command plume
knows (and of the commands a [signature file](signatures.md) describes).

```tcl
puts "done"x
```

reports `extra characters after close-quote`, and `set x {a` at the end of a
file reports `missing close-brace`.

## `brace-in-comment`

**Severity:** warning. **Mode:** standard.

Reports a comment with unbalanced braces inside a braced body. Tcl matches
the braces of a body before it knows which lines are comments, so a `{` in a
comment still needs its `}`.

```tcl
# Bad: the two halves only balance by luck, and deleting either breaks the proc.
proc p {} {
    # if {$debug} {
    puts a
    # }
}

# Good
proc p {} {
    # if {$debug} {puts a}
    puts a
}
```

**Stays quiet** for comments at the top level of a file (outside any
braces), and for a block of consecutive comment lines whose braces balance
together (commented-out code).

## `comment-continuation`

**Severity:** warning. **Mode:** standard.

Reports a comment that ends in `\`. The backslash continues the comment, so
Tcl skips the next line too.

```tcl
# Bad: "set mode fast" never runs.
# use the fast mode by default \
set mode fast
```

**Stays quiet** when the swallowed line is blank, is a comment itself, or is
indented deeper than the comment (the rest of a commented-out command). It
also stays quiet for the way a script started by `sh` hands itself to
`tclsh`, a comment among the first lines of the file that swallows an `exec`:

```tcl
#!/bin/sh
# the next line restarts using tclsh \
exec tclsh "$0" ${1+"$@"}
```

## `misplaced-comment`

**Severity:** warning. **Mode:** standard.

Reports a `#` word after a command's arguments. `#` starts a comment only
where a command could start; elsewhere it is an argument.

```tcl
set retries 3 # per stage    ;# Bad: set gets 5 arguments
set retries 3 ;# per stage   ;# Good
```

**Stays quiet** unless the `#` word makes the argument count of a command
plume knows wrong (`puts #` and `set color #ff0000` are fine). When it
reports, `command-args` doesn't report the same call. Commands plume doesn't
know (vendor commands without a signature file) are never checked.

## `unopened-quote`

**Severity:** warning. **Mode:** standard.

Reports a `"` in the middle of a bare word. Tcl reads it as a literal quote
character, not as the start of a string.

```tcl
puts -nonewline"done"     ;# Bad: prints -nonewline"done"
puts -nonewline "done"    ;# Good
```

**Stays quiet** for escaped quotes (`a\"b`), quotes in braces, and the
words of an expression (`expr` reads quotes itself).

## `trailing-whitespace`

**Severity:** warning. **Mode:** strict. **Fix:** yes.

Reports spaces and tabs at the end of a line, between words or commands or
at the end of a comment. A backslash followed by a space at the end of a
line is reported on its own: `\ ` is an escaped space, not a line
continuation, so the next line becomes a separate command.

```tcl
report_timing -max_paths 10 \␠
    -nworst 1
```

**Fix:** delete the whitespace. There is no fix for `\ ` (you need to decide
whether a continuation was meant), or for whitespace after a `\` that ends a
comment (removing it would make the comment swallow the next line).

As the rule is only in `strict`, `plume check --fix` and an editor's
`source.fixAll` don't trim lines by default: select the rule for that.
`plume format` always trims them.

**Stays quiet** for whitespace inside braced data or a quoted string: it is
part of a value.

## `line-length`

**Severity:** warning. **Mode:** strict.

Reports a line longer than `line-length` characters (default 100, set in
[`plume.toml`](configuration.md)). Characters are counted, not bytes.

**Stays quiet** for lines that contain a URL (`://`), which can't be
wrapped.

`plume format` breaks the lines it can break without changing a value, at
the same length and whether or not the rule is on. What it leaves is still
reported: long comments, strings and braced data.

## `command-args`

**Severity:** error. **Mode:** minimal.

Reports calls of known commands, of procs, and of TclOO methods and
constructors, that Tcl would reject: the wrong number of arguments, an
unknown or ambiguous subcommand or option, an option missing its value,
a malformed `if`, `try`, or `foreach`, or a literal argument that can't be
right. The messages are Tcl's own.

```tcl
string range $name 0             ;# wrong # args: should be "string range string first last"
lsort -bogus $l                  ;# bad option "-bogus": must be -ascii, ...
if {$x} {a} elsif {$y} {b}       ;# reported at "elsif", like Tcl's own error
proc p {a {b 1}} {}
p                                ;# wrong # args: should be "p a ?b?"
```

Known commands are the Tcl 8.6 built-ins, TclOO, the packages that ship with
Tcl, and whatever your [signature files](signatures.md) describe.

A literal argument is one without substitutions. plume reports it when Tcl 8.6
rejects it whatever else the script does:

```tcl
incr n abc                       ;# expected integer but got "abc"
lindex $x foo                    ;# bad index "foo": must be integer?[+-]integer? or ...
array set opts {a 1 b}           ;# list must have an even number of elements
string is integr $x              ;# bad class "integr": must be alnum, alpha, ...
return -code eror $msg           ;# bad completion code "eror": must be ok, error, ...
open $f rw                       ;# illegal access mode "rw"
format "%s: %d" $name            ;# not enough arguments for all format specifiers
switch $x {1 {puts one} 2}       ;# extra switch pattern with no body
expr {sqrt($a, $b)}              ;# too many arguments for math function "sqrt"
```

It checks integers, indexes, booleans, dictionaries and lists of pairs, fixed
words (the classes of `string is`, the origin of `seek`), access modes, the
values of `-blocking`, `-buffering`, `-buffersize` and `-translation` of a
channel, the format strings of `format` and `scan`, and the number of
arguments of a math function. Numbers are read as Tcl 8.6 reads them: `08` is
no integer, and `0x1F`, `{ 5 }` and `1+1` (as an index) are fine. A signature
file can ask for the [same checks](signatures.md#checked-literals).

Across the [workspace](workspace.md), it also checks:
- calls of procs defined in the files the file sources or that source it,
  and in the packages it requires, with the name as called (a proc
  imported with `namespace import` is `fmt`, not `util::fmt`):

  ```tcl
  package require flowlib
  flowlib::util::fmt_ns $wns 2 ns    ;# wrong # args: should be "flowlib::util::fmt_ns value ?digits?"
  ```

- method calls on an object whose class plume knows (`my scale 1 2`,
  `$rect scale 1 2` after `set rect [Rect new …]`, `obj scale 1 2` after
  `Rect create obj …`), with the method looked up in the class, its
  mixins and its superclasses, as in Tcl;
- constructor calls (`Rect new`, `Rect create r`), with the constructor
  inherited from a superclass when the class has none, and any arguments
  accepted when no class of the hierarchy has one:

  ```tcl
  oo::class create Circle {constructor {name radius} {...}}
  set c [Circle new io_ring]         ;# wrong # args: should be "Circle new name radius"
  ```

**Stays quiet** for:
- a literal argument in a `catch`, or in the body of a `try` with an `on
  error` or `trap` handler: a script may be after the error;
- a literal argument that is wrong only sometimes or only for its value: an
  integer out of range, a value that doesn't fit its `%d`, a regular
  expression, an unknown encoding, a channel option that plume doesn't know;
- the word of `exit`, which many tools replace with one that takes options
  (`exit -force`);
- a math function that a visible file may define itself;
- a word that [`missing-dollar`](#missing-dollar) reports, and a `switch` list
  thrown off by a comment that [`suspicious-switch`](#suspicious-switch)
  reports, when that rule is on;
- calls with an `{*}` word to a proc or a method (the count is unknown);
- commands plume doesn't know, such as vendor commands without a signature;
- a call whose name a proc of the file, or of a file it sees, redefines
  (plume can't tell which one runs): a `proc` named `X` or `ns::X` stops
  calls to `X` from being checked against the built-in, and so does a global
  one in any file of the workspace when the checked file sees [code plume
  can't read](workspace.md#code-plume-cant-read). A `rename`, `interp alias`
  or `namespace import` onto the name counts as such a `proc` does, in the
  file too (see [the workspace](workspace.md#procs));
- a proc that two files the checked file sees define with different
  parameters (a file shared by two tools' flows, each with its own
  `report`), and a name some file renames, aliases or creates as another
  command;
- a constructor that several definitions give a class with different
  parameters, when one of them may not run (it is in an `if`, or in a proc);
- methods and constructors of a class plume can't see whole, and the other
  TclOO cases listed under [`unknown-method`](#unknown-method);
- a call from outside the object of a method that isn't exported
  (`$r Check 1`): Tcl fails with `unknown method` whatever the arguments,
  so only [`unknown-method`](#unknown-method) reports it;
- the options of `source`. Vendor shells add their own (`source -echo
  -verbose run.tcl` in Fusion Compiler, Design Compiler and PrimeTime), so
  only the file name is checked.

Vendor shells extend some other built-ins too. If your tool's version of a
built-in takes arguments Tcl's doesn't, write a signature for it: a
[signature file](signatures.md#vendor-shells-that-extend-built-ins) replaces
the bundled signature of the same name.

## `abbreviated-name`

**Severity:** warning. **Mode:** strict. **Fix:** yes.

Reports a subcommand or option written as a unique prefix of its full name.
Tcl accepts these, but they are hard to read and break when a later version
adds a name with the same prefix.

```tcl
string len $s        ;# Bad
lsort -dict $names   ;# Bad
string length $s     ;# Good
```

**Fix:** replace the word with the full name.

**Stays quiet** for ambiguous prefixes (those are `command-args` errors),
for calls plume couldn't fully match against the signature, and for calls
of a command that a proc of the file, or of a file it sees, redefines
(`proc lsort {args} {...}` in a sourced file).

## `unknown-command`

**Severity:** warning, or error for a misspelled Tcl command and a stray
`else`.
**Mode:** strict; the errors in standard too.

Reports a call of a command that nothing defines: not a built-in, not a
command of a bundled package or a signature file, not a proc, class,
object, alias, or ensemble created in the same file or in a file it sees
(the files it sources, the files that source it, and the packages they
require; see [the workspace](workspace.md)).

```tcl
foo_tool -x 1    ;# unknown command "foo_tool"
```

A math function is a command too (`tcl::mathfunc::NAME`), so an expression
that calls one nobody defines is reported here: `expr {sqr($x)}` gives
`unknown math function "sqr"`.

Such a warning is only in `strict` because a file usually uses commands that
other files, or the EDA tool, define. Turn it on for self-contained scripts,
or once your vendor commands have [signature files](signatures.md).

A name that is one slip away from a built-in Tcl command (a letter too many,
left out, or replaced, or two neighbours swapped) is an error, and `standard`
reports it:

```tcl
foreach f $files {
    if {$f eq ""} {braek}    ;# unknown command "braek"; did you mean "break"?
}
```

It stays an ordinary unknown command, for `strict`, when the name:
- has fewer than 4 characters, contains `::`, or starts with another letter
  than the command;
- is the command with another end: `putsx`, `exec2` and `renames` are often
  helpers, or a tool's commands. A last letter that is left out or repeated
  (`regex`, `breakk`) is a slip;
- differs by letter case, a digit or an underscore (`forEach`, `up_date`);
- is a command of an EDA tool, Tk, Unix or a later Tcl, or a plain word
  (`edit`, `flash`, `chain`, `clone`, `upload`);
- is one that the file asks about with `info commands` or `info procs`;
- is close only to a command of a package.

A name that is one slip away from a proc of your project is
[`misspelled-proc`](#misspelled-proc)'s, and reported here only while that rule
is off.

An `else` or `elseif` on a line of its own is a command to Tcl, which ends the
script there, so it is an error too when an `if` is the command before it:

```tcl
if {$fast} {
    set effort low
}
else {                      ;# unknown command "else"
    set effort high
}
```

It is reported wherever it stands, unless the file or one it sees defines the
name or handles unknown commands (`proc unknown`).

**Stays quiet**, for all other errors and warnings alike:
- from the first command that may define commands plume can't see,
  onwards: a `source` it can't follow (a computed path, or a missing
  file), `load`, `auto_load`, an `interp alias` with a computed target, a
  `package require` it can't follow (a missing package, a known extension
  such as `Thread` or `Tk`, or one whose `pkgIndex.tcl` entry it can't
  read), or a `namespace import` of commands plume has no procs for. A
  `source` or `package require` that plume follows keeps the check going,
  and so does a relative `source` it can't find (`source setup.tcl`: the
  file may be in the run directory). `package require` of `http`,
  `msgcat`, `tcltest`, `platform`, `platform::shell`, `opt`, `Tcl` or
  `TclOO` keeps it going too;
- inside proc, method, and lambda bodies once the file has any such command
  (a body runs when it is called, maybe after it);
- for the whole file when it defines `proc unknown`, calls `namespace
  unknown`, or creates a proc, rename, or alias with a computed name, or
  when any file it sees does one of these or has a command from the first
  bullet.

## `misspelled-proc`

**Severity:** warning. **Mode:** standard.

Reports a call of a command that nothing defines and whose name is one slip away
from a proc of the file, or of a file it sees:

```tcl
proc report_summary {design} {...}

report_sumary $top    ;# unknown command "report_sumary"; did you mean "report_summary"?
```

A tool has commands that plume doesn't know, and a wrapper is often named almost
like the command it wraps. So the rule takes only a name that nobody can have
meant, by the conditions for
[misspelled variables](#unknown-variable):
- the file writes it once, comments and strings included, and no other file it
  sees calls it;
- one word of it differs, by one letter, with the same first and last letter
  and at least 4 letters (`get_cell` and `get_cells`, or `write_sdc` and
  `write_sdf`, are two names), and it isn't a word that scripts use, nor
  another spelling (`analyze` and `analyse`), nor in another name of the file;
- the right name, in its place, would run the proc;
- the call isn't in the body of that proc, which may wrap it, nor in a `catch`.

**Stays quiet** wherever [`unknown-command`](#unknown-command) does: after a
`source` that plume can't follow, for example, and for a name that is closer to
a built-in Tcl command, which that rule reports.

If the name is a command of your tool, a [signature file](signatures.md) or a
`noqa` comment says so. A `noqa` of `unknown-command` covers this rule too;
`ignore = ["unknown-command"]` doesn't.

## `redefined-builtin`

**Severity:** warning. **Mode:** standard.

Reports a `proc` whose name is a command plume's bundled signatures
describe (a Tcl built-in, or a command of a package that ships with Tcl),
which replaces it for the whole interpreter. Commands that only your own
[signature files](signatures.md) describe aren't reported: those files
usually describe the procs your project defines.

```tcl
proc lmap {varName items body} {...}    ;# Bad: replaces Tcl 8.6's lmap
```

**Stays quiet** for a conditional definition, such as a backport guarded by
`if {[info commands lmap] eq {}} {...}` or by an early `return` before it
(not one that `catch` takes, or a `return -code error`), for a proc in a
namespace
(`namespace eval cfg {proc set {k v} {...}}` defines `cfg::set`), for
`msgcat::mcunknown`, which its manual page tells applications to redefine,
and when the command was renamed earlier in the file, the wrapping idiom:

```tcl
rename exit __exit
proc exit {{code 0}} {
    cleanup
    __exit $code
}
```

A call at the top level of the file above such a `proc` still runs the
bundled command, and isn't read as a call of the proc.

## `proc-redefined`

**Severity:** warning. **Mode:** standard.

Reports a second definition of a proc, with different parameters, in the
same file. Only the last one survives, so callers written for the first
break.

```tcl
proc ::util::warn {msg} {...}
proc ::util::warn {msg {code ""}} {...}    ;# Bad
```

**Stays quiet** when the parameters are the same, when either definition is
conditional (inside an `if`, a `catch`, a proc body, ...), and when the proc
is renamed between the two definitions (`rename p p_orig`, the wrapping
idiom).

## `dynamic-code`

**Severity:** warning. **Mode:** strict.

Reports a script argument that is a lone variable or command substitution:
its code is only known when it runs, so plume can't check it (and neither
can a reader).

```tcl
set on_fail {log ERROR "failed"}
if {$count > 0} $on_fail       ;# Bad
if {$count > 0} {log ERROR "failed"}   ;# Good
```

**Stays quiet** for:
- scripts run at the global level, usually later (`after`, `fileevent`,
  `chan event`, `package ifneeded`, `uplevel #0`);
- a script built with `[list ...]`;
- a proc parameter passed on (`proc with_stage {body} {uplevel 1 $body}`):
  the script is checked where it is written.

A quoted or mixed word (`"puts $x"`) is `unbraced-body`'s, not this rule's.

## `unbraced-body`

**Severity:** warning. **Mode:** standard.

Reports a script argument in quotes, or a bare word mixing text and
substitutions. Its substitutions happen once before the script runs, and
again when it runs: a value with a space, bracket, or `$` in it breaks the
script.

```tcl
catch "report_power -outfile $f" msg    ;# Bad
catch {report_power -outfile $f} msg    ;# Good
```

**Stays quiet** for global-level callbacks (`after 100 "puts $x"` is a common,
deliberate idiom) and for a bare command name (`if {$done} break`).

## `eval-concat`

**Severity:** warning. **Mode:** standard.

Reports `eval` with several arguments, or `uplevel` with several script
words. Both join their arguments with spaces and parse the result again, so a
value with a space or a special character in it becomes several words, or
code.

```tcl
eval optDesign -postRoute $opts          ;# Bad
optDesign -postRoute {*}$opts            ;# Good
eval [list optDesign -postRoute] $opts   ;# Good (the pre-8.5 idiom)
```

**Stays quiet** when an argument is `[list ...]` or `{*}`-expanded, for
`uplevel $level $script` (a level and one script), and when every script
word is plain text without quotes, braces or escapes (`uplevel 1 namespace
current`): joining those changes nothing.

## `unbraced-expr`

**Severity:** warning. **Mode:** standard. **Fix:** when safe.

Reports an expression that isn't braced, for `expr` and the conditions of
`if`, `while`, and `for`, when it has a substitution (or several words with
braces or quotes among them). Tcl substitutes it once as a command argument
and again as an expression: that is slower, and a value holding expression
text is evaluated as an expression.

```tcl
set util [expr $used * 100.0 / $total]      ;# Bad
set util [expr {$used * 100.0 / $total}]    ;# Good
```

**Fix:** brace the expression, when the braced expression parses and each
substitution in it is a whole operand. An expression that is a single
substitution (`expr $e`, `if $cond`, `expr [join $l +]`) gets no fix: it
most likely holds or builds expression text on purpose.

```tcl
set a "3 + 4"
expr $a      ;# 7: Tcl substitutes "3 + 4" and evaluates it
expr {$a}    ;# "3 + 4": the braced expression reads the value
```

The fix still changes behavior when a variable inside a larger expression
holds expression text rather than a value (`expr $a * 2` with `a` set to
`"3 + 4"`): this is the double substitution the rule warns about, but code
may rely on it. Review the fix where a variable may hold an expression.

Nested unbraced expressions (`if [expr $x] {}`) give two findings whose fixes
overlap: bracing the condition, and bracing the inner `expr`. `--fix` applies
one, and the other in its next round.

## `redundant-expr`

**Severity:** warning. **Mode:** standard. **Fix:** when the text allows it;
safe around an operator other than `**`.

Reports `[expr ...]` used as an operand of an expression, which can hold the
inner expression directly.

```tcl
if {[expr {abs($wns)}] > 0.05} {...}    ;# Bad
if {abs($wns) > 0.05} {...}             ;# Good
```

**Fix:** replace `[expr {x}]` with `(x)`, when the inner `expr` has one
braced, valid argument with no backslash in it.

## `expr-syntax`

**Severity:** error. **Mode:** minimal.

Reports a braced expression Tcl can't parse: a missing operand, an unknown
operator, unbalanced parentheses, or a number with a leading zero that isn't
octal. It checks the expressions of `expr`, `if`, `while`, `for`, and every
other known command that takes one.

```tcl
if {[llength $argv] >} {...}    ;# missing operand
if {$month == 08} {...}         ;# invalid octal number "08"
```

**Stays quiet** about `08` in a `catch`, and in the body of a `try` with an
`on error` or `trap` handler.

[`unknown-command`](#unknown-command) reports unknown math functions, and
[`command-args`](#command-args) those with the wrong number of arguments.

## `string-compare-op`

**Severity:** warning. **Mode:** strict.

Reports `==` or `!=` with a literal operand that isn't a number. These
operators compare as numbers whenever both sides look like numbers, so
`"1.0" == "1"` is true; `eq` and `ne` always compare strings.

```tcl
if {$mode == "setup"} {...}    ;# Bad
if {$mode eq "setup"} {...}    ;# Good
```

**Stays quiet** when the literal is a number as Tcl reads one (`"12"`,
`" 12 "`, `"1e3"`, `0x1F`, `Inf`, ...), and for `$a == $b`.

## `suspicious-switch`

**Severity:** warning. **Mode:** standard.

Reports `switch` calls that probably don't do what they say:
- a pattern that starts with `#`: a comment inside the arm list is read as
  patterns and bodies;
- a last body of `-`, which falls through to nothing;
- a last pattern `others` with no `default`: `others` is a literal pattern,
  not a catch-all;
- a switch string that is a constant.

```tcl
switch -- $level {
    # most severe first
    error {return 3}
    others {return 0}
}
```

reports two findings. On line 2, `#` is a pattern and `most` its body (the
comment's words are arms too). On line 4, `others` matches only the string
"others".

**Stays quiet** for a `#` pattern with a braced body (`#* {puts comment}`
with `-glob` is deliberate) and when the arm list isn't written out.

## `unknown-variable`

**Severity:** error, or warning for a misspelled name that plume can't be sure
of.
**Mode:** standard; the errors in minimal too.

Reports a read of a variable that nothing in a proc, method, or lambda body
sets, declares, or links, so the read fails with `can't read "x": no such
variable`.

```tcl
namespace eval cfg {
    variable verbose 0
    proc show {} {return $verbose}    ;# Bad: needs "variable verbose"
}
```

In a file that other files source, or a package's file, it also checks
global and namespace code: a read of a global that no file the checked
file sees sets (see [what each file sees](workspace.md#what-each-file-sees)).

```tcl
# flow/run.tcl
set run_dir [file join runs $design_name]
source scripts/setup.tcl

# scripts/setup.tcl
puts $rundir    ;# Bad: can't read "rundir": no such variable
```

**Tool globals:** EDA tools set globals of their own
(`synopsys_program_name`, `search_path`, the variables your launch script
sets). A global that the flow's root script reads without setting counts
as set by the tool for every file that script loads. A global that only a
sourced file reads is reported: list it in
[`known-globals`](configuration.md#project-known-globals).

**Misspelled names:** in every other file (a flow script that a tool
runs, or one with a computed `source`) a global may come from somewhere plume
can't see. There, global and namespace code gets a warning only for a name
that is one slip away from a variable the file sets above it:

```tcl
source $env(FLOW_SETUP)
set clock_period 2.0
create_clock -period $clock_perod clk
# can't read "clock_perod": no such variable; did you mean "clock_period"?
```

The same holds for a proc, method or lambda body in which plume can't see every
variable, because it runs `eval $script`, a computed `source`, or a proc that
sets variables of its caller. There the name is compared with the parameters
and the linked variables too:

```tcl
proc report {name clock_period} {
    eval $::hooks(report)
    puts "$name: $clock_perod"    ;# did you mean "clock_period"?
}
```

It takes all of these:
- the file writes the misspelled name once, comments and strings included,
  and no other file it sees sets, declares or reads it: a variable that a
  tool sets is normally used more than once;
- one word of the name differs (words are split at `_`, and at a capital
  after a small letter), and it has at least 4 letters, 5 when a letter is
  replaced, with the same first letter. The last letter is the same too, or
  the last two are swapped: `corner` and `corners`, or `vdda` and `vddd`, are
  two names;
- the names don't differ only by a digit or by letter case;
- the word isn't one that scripts use (`stack` next to `slack`, `site` next
  to `size`), nor in another name of the file;
- the file sets the other name in the same scope, by a name written out, and
  as an array if the read is of an array;
- nothing in the file may set the name by a computed one: `set $name $value`,
  `dict with`, or text that goes with it (`set clock_$x 1`);
- for global and namespace code, the file isn't sourced from a proc body; for a
  body, no file it sees has the name in an `uplevel`, `upvar` or `tailcall`.

If such a variable does come from the tool, list it in `known-globals`.

A method defined in another file than its class (`oo::define C method m
{...}`) is checked against the `variable` declarations of `C` in every
file plume sees.

**Stays quiet:**
- but for [misspelled names](#unknown-variable), at the global and
  namespace level of a file nothing sources (a flow
  script the tool runs may read any global the tool sets), of a file
  sourced from a proc body or a `namespace eval`, and of any file that
  sees code plume can't read: a computed or missing `source`, an `eval` of
  a variable, a missing package, `load`, a top-level call of a proc or
  method that reaches into its caller's frame (`set_default $var $val`
  with `upvar 1 $var v`), ... (the full list is in
  [the workspace](workspace.md#code-plume-cant-read));
- for Tcl's own globals (`env`, `argv`, `auto_path`, `tcl_platform`,
  `errorInfo`, ...), Tk's (`tk_version`, ...), the `known-globals`, a read
  inside `catch`, and a variable of another namespace (`$::other::v`);
- in the methods of a class plume can't see created, whose `variable`
  declarations aren't all literal in every file it sees, or that code plume
  can't read may add some to: the class may declare more variables
  elsewhere;
- for reads of a variable inside a command whose expression asks `info exists`
  or `array exists` for it (`if {[info exists x]} {...}`, with all its
  branches), or for a computed name (`[info exists $name]`). For the errors in
  global and namespace code, all other variables read in that command count as
  asked for too, since a tool may set several together. So they do in a body,
  when nothing in it sets the variable that is asked for and it called a
  command plume doesn't know before;
- when a call may set the variable: a word that could be a variable name
  (bare, or quoted or braced without substitutions), passed to an unknown
  command, a proc of the file, `my`, or `next`, may be one the callee sets
  with `upvar` (`redirect -variable rpt {...}`, `parse_proc_arguments -args
  $args opts`, `setit x`), and so may any name in braced code passed to such
  a command;
- but for [misspelled names](#unknown-variable), for the whole body when
  variables may be created that plume can't see:
  `eval` or `uplevel` of a script that isn't braced, `dict with`, `source`,
  `info vars`, `set $name` and other computed variable names, a script
  argument plume can't read (`catch $body`, `if 1 $script`), or a call of a
  known command whose `{*}` or computed words may hide a variable name;
- but for misspelled names, for the whole body when it calls a proc, of this
  file or one it sees, that links names or runs code in its caller's frame, by itself or through the
  procs and methods it calls (see [the workspace](workspace.md#procs));
- for a variable that some method sets in its caller under a literal name,
  in a body that calls a computed method (`$obj $method`, `{*}$call`).

## `possibly-unset-variable`

**Severity:** warning. **Mode:** strict.

Reports a read of a variable that the body sets somewhere, but not on every
path to the read.

```tcl
proc parse_slack {line} {
    if {[regexp {slack\s+(-?[0-9.]+)} $line -> value]} {
        set slack $value
    }
    return $slack    ;# Bad: unset when the line doesn't match
}
```

A write covers a read when it runs first on every path:
- a parameter;
- a write or a link (`global`, `upvar`, `variable`) earlier in the same
  script or an enclosing one, including one in a condition that always runs (`if {[catch {...} msg]} {return $msg}`, `while
  {[gets $f line] >= 0} {...}`) and in a `for` start script;
- an `if` that is always true (`if 1 {...}`), an `if` with an `else`, or a `switch` with a `default`, that writes it in
  every branch; branches that leave (`return`, `error`, `break`, `continue`,
  a `try` whose handlers all leave) don't need to;
- a loop variable, read in the loop's body; after the loop only for `foreach
  ... break` or a loop over literal lists that aren't empty;
- a `switch -matchvar` or `-indexvar` variable, read in one of its bodies;
- a `regexp` match variable, only where the match must have succeeded: the
  `regexp` call is the whole condition of an `if`, `elseif`, or `while`, or
  an operand of its top-level `&&` chain, and the read is in the body that
  condition guards or in a later `&&` operand. Not past `||` or `?`, not in
  the `else` or later branches, and not under `!` or a comparison. Two
  negated forms count: the plain `else` body of `if {![regexp ...]}`, and
  reads after `if {![regexp ...]} {...}` whose body leaves or sets the
  variables. `scan` and `binary scan` never count: they may set only some
  of their variables.

**Stays quiet** wherever `unknown-variable` does, for all reads inside a
command whose expression calls `info exists`, for reads inside a `catch` or a
`try` with an error handler, and for class variables in methods.

## `unused-variable`

**Severity:** warning. **Mode:** standard.

Reports a variable that a proc, method, or lambda body assigns but never
reads: usually a typo, or leftover code.

```tcl
proc place {} {
    set started [clock seconds]    ;# Bad: never read
    place_opt_design
}
```

Only plain assignments count: `set`, `append`, `lappend`, `incr`, `lset`,
`array set|unset`, and `dict set|unset|append|lappend|incr`.

A method defined in another file than its class is checked too, knowing
the class's `variable` declarations from every file plume sees.

**Stays quiet** for loop variables, match variables (`regexp ... -> m`),
`catch` results, names starting with `_`, class variables, variables
linked with `global`, `upvar`, or `variable`, a name that appears anywhere
else in the body (as a bare word, or as `$name` in braced text such as a
`subst` template), and bodies with `eval`, `uplevel`, `subst`, or other
code that may read any variable, such as a call of a proc that reaches into
its caller's frame. It also stays quiet for a name that some
`upvar` of the file, or of another file it sees, links from its caller, in a
body that calls a command by a computed name (`$handler $x`), which may be
that proc; and for a variable that the last command of the body writes with
`set`, `append`, `lappend`, `incr`, `lset` or a `dict` subcommand, whose
value the body returns. When the last command is an `if`, `switch` or `try`,
that goes for the last command of each of its branches:

```tcl
proc label {ok} {
    if {$ok} {set text pass} else {set text fail}    ;# Good: the result
}
```

## `unused-parameter`

**Severity:** warning. **Mode:** strict.

Reports a proc, method, or lambda parameter that the body never uses.

```tcl
proc summary {unused} {puts "Summary"}
```

It is only in `strict` because a parameter is often unused on purpose (a
callback's fixed signature).

**Stays quiet** for `args`, names starting with `_`, and bodies that may
read any variable (`eval`, `uplevel`, ...).

## `missing-dollar`

**Severity:** warning. **Mode:** standard. **Fix:** yes.

Reports a bare word that names a variable where the command takes a value,
in a proc, method, or lambda body. `llength cells` is the length of the
one-element list `cells`, not of the variable.

```tcl
proc count {cells} {
    return [llength cells]     ;# Bad: always 1
    return [llength $cells]    ;# Good
}
```

**Fix:** add the `$`.

It checks only these value positions, where a literal name is almost never
meant: the list of `llength`, `lindex`, `lrange`, `lreverse`, `join`,
`lsort`, and `lsearch`; the string of `string length`; the increment of
`incr`; and the dictionary of `dict get|size|keys|values|exists`.

**Stays quiet** at the global level, and when nothing earlier in the body
sets or links a variable of that name, or takes it as a parameter.

## `dollar-in-name`

**Severity:** warning. **Mode:** standard.

Reports `$name` where a command takes a variable name it writes: `set $x 1`,
`incr $i`, `lappend $l a`, or the local name of `upvar` (`upvar 1 a $b`).
The value of the variable is used as the name, which is rarely meant.

```tcl
incr $count    ;# Bad: increments the variable named by count's value
incr count     ;# Good
```

`upvar 1 $name v` is the normal idiom (`$name` is the caller's variable) and
isn't reported.

**Stays quiet** for names ending in `name` or `var` (`set $varName 1`,
`$arr_name`), for positions that take a dynamic name on purpose (`global
$x`, `unset $x`, `info exists $x`), for reads (`[set $x]`), and for `upvar
$v $v`.

## `array-scalar-mismatch`

**Severity:** error. **Mode:** minimal.

Reports a variable used both as an array and as a scalar in one scope, which
fails at runtime (`can't read "a": variable is array`).

```tcl
proc histogram {values} {
    foreach v $values {incr bins([expr {int($v)}])}
    return [llength $bins]    ;# Bad: bins is an array
}
```

**Stays quiet** when the variable is `unset` in the scope, when it is linked
(`global`, `upvar`, `variable`, `my variable`, `namespace upvar`; its shape is
decided elsewhere), when the two uses are in different branches of an `if`
or `switch`, and for commands that accept both (`array exists`, `array
size`, `array names`, `array get`, `array unset`, `info exists`).

## `proc-params`

**Severity:** warning, or error for parameter lists Tcl rejects.
**Mode:** standard; the errors in minimal too.

Checks the parameter lists of `proc`, methods, constructors, and `apply`
lambdas.

Errors (Tcl refuses the definition): `too many fields in argument specifier
"a b c"`, `argument with no name`, `formal parameter "a(x)" is an array
element`, `formal parameter "a::b" is not a simple name`.

Warnings (accepted, but not what they look like):
- `"args" is only special as the last parameter`;
- `parameter "b" has no default but follows a parameter with one` (the
  default can never be used);
- `"args" can't have a default`;
- `duplicate parameter "a"`.

```tcl
proc fmt {{digits 3} value} {...}    ;# Bad: digits must always be passed
proc fmt {value {digits 3}} {...}    ;# Good
```

## `package-not-found`

**Severity:** warning. **Mode:** minimal.

Reports a `package require` that finds no package, or no version that
satisfies its requirements. Tcl fails there with `can't find package`, so
the script stops before it does anything with the package.

plume searches the workspace, `TCLLIBPATH`, the
[`package-paths`](configuration.md#project-package-paths), the
directories that workspace files add with a static `lappend auto_path`,
and the default `auto_path` of a Tcl interpreter (see
[`tclsh`](configuration.md#project-tclsh)); the packages that ship with
Tcl are always found. [Finding packages](workspace.md#finding-packages)
has the details.

```tcl
package require flowshapes     ;# Bad: package "flowshapes" can't be found in the workspace or on the package path
package require vendorlib 2.0  ;# Bad: package "vendorlib" has no version that satisfies 2.0 (found 1.4)
package require vendorlib 1.2  ;# Good: 1.4 satisfies 1.2
```

**Stays quiet** for a tried require (`catch {package require registry}`,
`try {...} on error`, `if {[catch {package require ...}]}`), a computed
name or version, the extensions that ship with the Tcl sources (`Tk`,
`Thread`, `Itcl`, `sqlite3`, `tdbc`, `Ttrace`, and `registry` and `dde` on
Windows), a package that a file
the require's file can see provides itself (`source lib/flowlib.tcl`, where
`flowlib.tcl` has `package provide flowlib 1.2`, then
`package require flowlib 1.0`) in a version that satisfies the require or
a computed one, and every require in a file that sees an `auto_path`
change plume can't read (`lappend auto_path $dir`). A file checked on its
own (stdin without
`--stdin-filename`) never gets this finding.

A package that a script provides only to another interpreter (`$ip eval
{package provide x::plugin 1}`) is reported where this one requires it.

## `source-not-found`

**Severity:** warning. **Mode:** minimal.

Reports a `source` of a file that doesn't exist, when plume knows the
path for certain: an absolute path, or one built from `[info script]` or a
`pkgIndex.tcl`'s `$dir`. A missing file that a `package ifneeded` script
names is reported at the script. Tcl fails with `couldn't read file`.

```tcl
source [file join [file dirname [info script]] corners.tcl]   ;# Bad when corners.tcl isn't there
source [file join [file dirname [info script]] setup.tcl]     ;# Good
```

**Stays quiet** for a relative path (`source scripts/setup.tcl`: Tcl
reads it against the current directory, the run directory of an EDA flow,
which plume can't see), a computed one (`source $f`), a `source` that may
not run (tried with `catch`, inside `if {[file exists $f]}`, in a proc
body, in a callback), a path under a directory plume can't read, and a
missing file of a `package ifneeded` that is itself tried or conditional
(a `pkgIndex.tcl` that guards an entry by platform). See [following
`source`](workspace.md#following-source).

## `command-before-require`

**Severity:** warning. **Mode:** minimal.

Reports a call of a package's proc while a file is sourced, before the
package is required: later in the same file, or, when the file is sourced
by another one, only after the `source`. Tcl fails with
`invalid command name`.

```tcl
vendorlib::log info "start"     ;# Bad: "vendorlib::log" is a command of package "vendorlib", which is required later (line 2)
package require vendorlib
vendorlib::log info "start"     ;# Good
```

```tcl
# run.tcl
source [file join [file dirname [info script]] setup.tcl]
package require vendorlib

# setup.tcl
vendorlib::log info "setup"     ;# Bad: "vendorlib::log" is a command of package "vendorlib", which isn't required yet when this file is sourced
```

It reports a package only when something requires it later, so a package
that the tool loads before your script runs is never reported.

**Stays quiet** for:
- calls that may not run once, right then: in a proc body, a callback
  (`after`), an `if`, a `catch`, a loop, or `uplevel`;
- a package that ships with Tcl, or a known extension (a tool may load it
  first), and a proc that the file itself, or more than one package,
  defines;
- a call after anything that may have loaded the package: any `package
  require` of it earlier in the file (tried, in a proc, or with a computed
  name); a `source` or `package require` earlier in the file, or in the
  chains that source it, whose files require it or belong to it; or code
  plume can't read (`eval $s`, `source $f`, a relative `source` it can't
  find, `load`, ...).

A file checked on its own never gets this finding.

## `unknown-method`

**Severity:** warning. **Mode:** minimal.

Reports a TclOO method call that the object's class can't answer: no
class of its hierarchy (the class, its mixins and superclasses, and
`oo::object`) has the method, or the call comes from outside the object
and the method isn't exported (its name doesn't start with a lowercase
letter, or a class `unexport`s it and doesn't define it again after that).
Tcl fails with `unknown method`.

```tcl
oo::class create Rect {
    variable w h
    constructor {width height} {set w $width; set h $height}
    method area {} {expr {$w * $h}}
    method Check {} {...}
}
set r [Rect new 2 3]
$r area         ;# Good
$r aera         ;# Bad: unknown method "aera" for class "Rect"
$r Check        ;# Bad: method "Check" of class "Rect" isn't exported, so only "my Check" can call it
```

It checks `my m` in a method (against the class and every subclass plume
sees, so an abstract base class whose subclasses define the method is
fine), `$o m` when every write of `o` in its proc, or at the global
level, is `set o [C new …]` or `set o [C create name …]` of one class,
and `obj m` after `C create obj`. Classes and subclasses defined in other
files count (see [the workspace](workspace.md)).

**Stays quiet** for:
- a receiver whose class plume doesn't know: `[self] m`, `$o m` where `o`
  is a parameter or comes from a proc, or is written elsewhere (another
  file or proc that writes the global `o`);
- a class whose hierarchy plume can't see whole: a superclass or mixin it
  can't find, a `filter`, `deletemethod` or `renamemethod`, a computed
  method or class name, or a definition it can't read;
- a class with its own `unknown` method;
- a method whose `unexport` may not run (it is in an `if`, or in a proc);
- a method that one file defines and another `unexport`s, since plume
  can't always tell which runs first;
- `obj m` where a proc, `rename` or `interp alias` makes a command named
  `obj`, and `obj m` and `$o m` where some command is made under a computed
  name, or there is a `proc unknown` or `namespace unknown`;
- every class, when a file the checked file sees has code plume can't
  read, which may add methods (`source $::env(EXT)`, `eval $s`, a tried
  `package require` that finds nothing; see [the
  workspace](workspace.md#tcloo));
- `my m` and `$o m` in a workspace where a file runs `oo::objdefine` on
  an object (any instance may be that object, with methods of its own),
  calls on that object, and the calls of a class whose class object has
  methods of its own (`oo::define C self method …`);
- calls a method that runs code in its caller's frame (`uplevel 1`,
  `upvar 1`) may have retyped.

A subclass that plume doesn't read (in a repository outside the
workspace and the package path) can't count: if the only class that
defines `step` is there, `my step` in its base class is reported.
