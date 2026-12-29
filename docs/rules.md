# Rules

`plume check` runs the rules below. [The list](#the-list) gives each
one's severity, mode and fix.

plume would rather miss a mistake than report correct code. When a rule can't
be sure, it stays quiet, and each entry says when ("Stays quiet").

**Severity:**

- **error**: the code fails, or would fail, when Tcl runs it.
- **warning**: the code runs, but probably not as meant, or it is hard to
  check.

**Fix:** some findings come with one, where it is certain to do what the
finding says. A **safe** fix keeps the result of the code; an **unsafe** one may
change it. [`plume check --fix`](linter.md) applies the safe ones and
`--unsafe-fixes` the others too, `--format json` prints them, and
[an editor](editor.md#quick-fixes) offers each as a quick fix. In a file that
cancels a script of `after` by its text, a fix inside [such a
script](formatter.md#keeping-a-layout) is unsafe too.

## Modes

The mode says which rules a check starts from. Set it with `mode` in
[`plume.toml`](configuration.md#mode), or with `plume check --mode`. Each
mode has every rule of the one before it.

- `minimal`: the mistakes that fail when Tcl runs the code. It has the errors
  of `proc-params` and `unknown-variable`, and not their warnings.
- `standard`, the default: those, and the rules worth following in any
  script. It has the errors of `unknown-command` and its warnings about
  misspelled Tcl commands, and not its other warnings.
- `strict`: every rule, with those that report style (`trailing-whitespace`
  and `line-length`, which `plume format` takes care of), or code that is often
  right as it is.

A rule's mode in the list is the first that turns it on. `select` turns on a
rule of a later mode, and `ignore` turns one off.

## The list

| Rule | Severity | Mode | Fix |
|---|---|---|---|
| [`syntax-error`](#syntax-error) | error | minimal, can't be turned off | |
| [`brace-in-comment`](#brace-in-comment) | warning | standard | |
| [`comment-continuation`](#comment-continuation) | warning | standard | |
| [`misplaced-comment`](#misplaced-comment) | warning | standard | |
| [`unopened-quote`](#unopened-quote) | warning | standard | |
| [`trailing-whitespace`](#trailing-whitespace) | warning | strict | safe |
| [`line-length`](#line-length) | warning | strict | |
| [`command-args`](#command-args) | error | minimal | |
| [`abbreviated-name`](#abbreviated-name) | warning | strict | safe |
| [`unknown-command`](#unknown-command) | warning (some errors) | strict (misspelled Tcl commands: standard) | |
| [`misspelled-proc`](#misspelled-proc) | warning | standard | |
| [`redefined-builtin`](#redefined-builtin) | warning | standard | |
| [`proc-redefined`](#proc-redefined) | warning | standard | |
| [`dynamic-code`](#dynamic-code) | warning | strict | |
| [`unbraced-body`](#unbraced-body) | warning | standard | |
| [`eval-concat`](#eval-concat) | warning | standard | |
| [`unbraced-expr`](#unbraced-expr) | warning | standard | unsafe |
| [`redundant-expr`](#redundant-expr) | warning | standard | safe or unsafe |
| [`expr-syntax`](#expr-syntax) | error | minimal | |
| [`string-compare-op`](#string-compare-op) | warning | strict | |
| [`suspicious-switch`](#suspicious-switch) | warning | standard | |
| [`unknown-variable`](#unknown-variable) | error (some warnings) | standard (errors: minimal) | |
| [`possibly-unset-variable`](#possibly-unset-variable) | warning | strict | |
| [`unused-variable`](#unused-variable) | warning | standard | |
| [`unused-parameter`](#unused-parameter) | warning | strict | |
| [`missing-dollar`](#missing-dollar) | warning | standard | unsafe |
| [`dollar-in-name`](#dollar-in-name) | warning | standard | |
| [`array-scalar-mismatch`](#array-scalar-mismatch) | error | minimal | |
| [`proc-params`](#proc-params) | warning (some errors) | standard (errors: minimal) | |
| [`package-not-found`](#package-not-found) | warning | minimal | |
| [`source-not-found`](#source-not-found) | warning | minimal | |
| [`command-before-require`](#command-before-require) | warning | minimal | |
| [`unknown-method`](#unknown-method) | warning | minimal | |

## Suppressing findings

Every rule but `syntax-error` can be silenced with a comment. To turn a rule off
for a project or a directory, use `ignore` and `per-file-ignores` in
[`plume.toml`](configuration.md).

```tcl
set x [expr $a + 1] ;# noqa: unbraced-expr
set y [expr $b + 1] ;# noqa: unbraced-expr, line-length
set z [expr $c + 1] ;# noqa
report_timing -max_paths 10 \
    -nworst 1 ;# noqa: line-length
```

- `# noqa: rule-a, rule-b` turns off those rules on the comment's own line, and
  `# noqa` every rule. After a command continued with `\`, it covers all of the
  command's lines. Case doesn't matter, and the directive may follow other text
  in the comment (`;# slow on purpose # noqa: unbraced-expr`).
- `# plume: noqa-file rule-a rule-b` anywhere in a file turns those rules off
  for the whole file (commas or spaces between names), and
  `# plume: noqa-file` every rule.
- Only real comments count, not `noqa` inside a string or braced data. A braced
  argument of a command plume can't see into (a vendor command without a
  signature, or a proc of the file) may be a script, so a comment in it counts.
- Unknown rule names in a directive are ignored.
- `syntax-error` can't be suppressed. Listing it in `ignore`,
  `extend-ignore`, `per-file-ignores` or `--ignore` is a config error
  (exit code 2).
- [The language server](editor.md#quick-fixes) offers to add the comment, where
  it is certain to work.

## Code that never runs

An arm of `if` that a literal condition rules out never runs: `if 0 { ... }`,
`if {false} { ... }`, and every `elseif` and `else` after `if 1`. No rule
reports anything between its braces, not even a syntax error, and nothing in
it counts as defining, setting, requiring or sourcing anything. The
substitutions of a word that isn't braced still happen, so `if 0 "puts $x"`
reads `x`. A computed condition such as `{1 == 2}` is not folded.
`plume format` formats such an arm, unless it doesn't parse.

## Rules and the workspace

`plume check` reads the whole [workspace](workspace.md) and follows `source` and
`package require` across files and repositories. Where an entry says "a file it
sees", it means [these files](workspace.md#what-each-file-sees).

A file checked on its own (stdin without `--stdin-filename`) gets only what the
file itself shows, and nothing from `package-not-found`, `source-not-found`,
`command-before-require` and `unknown-method`.

## `syntax-error`

**Severity:** error. **Mode:** minimal; it can't be ignored or suppressed.

Reports a script Tcl can't parse: an unclosed brace, quote, or bracket,
extra characters after a close brace or quote, a missing `}` in `${…}`, or an
unbalanced close brace. It looks inside the bodies of every command plume
knows, and of the commands a [signature file](signatures.md) describes.

```tcl
puts "done"x    ;# extra characters after close-quote
set x {a        ;# at the end of a file: missing close-brace
```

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

**Stays quiet** for comments outside any braces, and for consecutive comment
lines whose braces balance together (commented-out code).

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
indented deeper than the comment (the rest of a commented-out command), and for
a comment among the first lines of a file that swallows an `exec`, the way a
script started by `sh` hands itself to `tclsh`.

## `misplaced-comment`

**Severity:** warning. **Mode:** standard.

Reports a `#` word after a command's arguments. `#` starts a comment only
where a command could start; elsewhere it is an argument.

```tcl
set retries 3 # per stage    ;# Bad: set gets 5 arguments
set retries 3 ;# per stage   ;# Good
```

**Stays quiet** unless the `#` word makes the argument count of a command
plume knows wrong (`puts #` and `set color #ff0000` are fine), so commands
without a signature are never checked. `command-args` doesn't report the same
call again.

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

**Severity:** warning. **Mode:** strict. **Fix:** safe, deletes the whitespace.

Reports spaces and tabs at the end of a line. A backslash followed by a space
at the end of a line is reported on its own: `\ ` is an escaped space, not a
line continuation, so the next line becomes a separate command.

```tcl
report_timing -max_paths 10 \␠
    -nworst 1
```

There is no fix for `\ ` (you need to decide whether a continuation was meant),
or for whitespace after a `\` that ends a comment (without it, the comment would
swallow the next line).

**Stays quiet** for whitespace inside braced data or a quoted string: it is
part of a value.

`plume format` always trims lines. `plume check --fix` and an editor's
`source.fixAll` do so only when this rule is on.

## `line-length`

**Severity:** warning. **Mode:** strict.

Reports a line longer than [`line-length`](configuration.md#line-length)
characters (default 100). Characters are counted, not bytes.

**Stays quiet** for lines that contain a URL (`://`), which can't be
wrapped.

`plume format` breaks the lines it can break without changing a value, at
the same length and whether or not the rule is on. What it leaves is still
reported: long comments, strings and braced data.

## `command-args`

**Severity:** error. **Mode:** minimal.

Reports a call that Tcl would reject: the wrong number of arguments, an unknown
or ambiguous subcommand or option, an option missing its value, a malformed
`if`, `try`, or `foreach`, or a literal argument that can't be right. The
messages are worded like Tcl's, but may differ in a detail, such as the name of
an argument.

```tcl
string range $name 0             ;# wrong # args: should be "string range string first last"
lsort -bogus $l                  ;# bad option "-bogus": must be -ascii, ...
if {$x} {a} elsif {$y} {b}       ;# reported at "elsif", like Tcl's own error
proc p {a {b 1}} {}
p                                ;# wrong # args: should be "p a ?b?"
```

It checks:

- **known commands:** the Tcl 8.6 built-ins, TclOO, the packages that ship with
  Tcl, and whatever your [signature files](signatures.md) describe;
- **procs** of the file, of the files it sees and of the packages it requires;
- **methods** of an object whose [class plume knows](workspace.md#tcloo)
  (`my scale 1 2`, `$rect scale 1 2` after `set rect [Rect new …]`), inherited
  ones too;
- **constructors** (`Rect new`, `Rect create r`), inherited ones too. A class
  with none accepts any arguments.

**Literal arguments:** a word without substitutions is reported when Tcl 8.6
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
regexp {a(b} $x                  ;# couldn't compile regular expression pattern: parentheses () not balanced
lsort -integer {1 b}             ;# expected integer but got "b"
fconfigure $f -encoding utf8     ;# unknown encoding "utf8"; did you mean "utf-8"?
fconfigure $f -bufering none     ;# bad option "-bufering"; did you mean "-buffering"?
```

It also checks booleans, dictionaries, the values of the options that every
channel has, and the format strings of `scan`; and of a regular expression the
parentheses, brackets and quantifiers. Numbers are read as Tcl 8.6 reads them:
`08` is no integer, and `0x1F` and `1+1` (as an index) are fine.

**Configure:** if your tool's version of a built-in takes arguments Tcl's
doesn't, [write a signature for
it](signatures.md#vendor-shells-that-extend-built-ins), which replaces the
bundled one. A signature file can also ask for the [literal
checks](signatures.md#checked-literals).

**Stays quiet** about any call:
- of a command plume doesn't know, such as a vendor command without a signature;
- with an `{*}` word, to a proc or a method (the count is unknown);
- of a name that a proc, `rename`, `interp alias` or `namespace import` of the
  file or of a file it sees redefines, or a proc that two files it sees define
  with different parameters: plume can't tell [which one
  runs](workspace.md#procs);
- of a constructor that several definitions give different parameters, when one
  of them may not run (it is in an `if`, or in a proc);
- of a method or constructor of a class plume [can't see
  whole](workspace.md#tcloo), or, from outside the object, of a method that
  isn't exported, which [`unknown-method`](#unknown-method) reports.

It also stays quiet about the options of `source` (Synopsys shells add `-echo`
and `-verbose`), the word of `exit` (many tools take `exit -force`), a math
function that a visible file may define itself, and what
[`missing-dollar`](#missing-dollar) or
[`suspicious-switch`](#suspicious-switch) reports when that rule is on.

A literal argument isn't reported:
- in a `catch`, or in the body of a `try` with an `on error` or `trap` handler:
  a script may be after the error;
- when it is wrong only sometimes or only for its value: an integer out of
  range, a value that doesn't fit its `%d`, an encoding or a channel option that
  plume doesn't know;
- when the value comes from a variable (`set d {a 1 b}; dict get $d a`);
- in a regular expression with an embedded option, a lookahead or a
  back-reference, one of `regexp -expanded`, and those of `lsearch` and
  `switch`.

## `abbreviated-name`

**Severity:** warning. **Mode:** strict. **Fix:** safe, writes the full name.

Reports a subcommand or option written as a unique prefix of its full name.
Tcl accepts these, but they are hard to read and break when a later version
adds a name with the same prefix.

```tcl
string len $s        ;# Bad
lsort -dict $names   ;# Bad
string length $s     ;# Good
```

**Stays quiet** for ambiguous prefixes (those are `command-args` errors),
for calls plume couldn't fully match against the signature, and for calls
of a command that a proc of the file, or of a file it sees, redefines.

## `unknown-command`

**Severity:** warning, or error for a misspelled Tcl command and a stray
`else`. **Mode:** strict; the errors, and every misspelled Tcl command, in
standard too.

Reports a call of a command that nothing defines: not a built-in, not a command
of a bundled package or a signature file, not a proc, class, object, alias, or
ensemble of the file or of a file it sees.

```tcl
foo_tool -x 1        ;# unknown command "foo_tool"
expr {sqr($x)}       ;# unknown math function "sqr"
```

Such a warning is only in `strict` because a file usually uses commands that
other files, or the EDA tool, define. Turn it on for self-contained scripts,
or once your vendor commands have [signature files](signatures.md).

**Misspelled Tcl commands:** a name that is one slip away from a built-in (a
letter too many, left out, or replaced, or two neighbours swapped) is an error:

```tcl
foreach f $files {
    if {$f eq ""} {braek}    ;# unknown command "braek"; did you mean "break"?
}
```

After code that may define commands (see "Stays quiet"), it is a warning, for a
name that is in the file once and not in a `catch`.

A name that somebody may have meant is an ordinary unknown command, for `strict`:
one of fewer than 4 characters, a likely helper (`putsx`, `up_date`), or a
command of an EDA tool, Tk, Unix or a later Tcl. `ste x 1` is reported when the
script uses `x`. [Misspelled names](workspace.md#misspelled-names) has every
condition.

A name one slip away from a proc of your project is
[`misspelled-proc`](#misspelled-proc)'s, and reported here only while that rule
is off.

**A stray `else` or `elseif`:** on a line of its own it is a command to Tcl,
which ends the script there, so it is an error when an `if` is the command
before it:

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

**Stays quiet** about all other names after code that may define commands plume
can't see: a computed or missing `source`, `load`, a `package require` it can't
follow, and [a few more](workspace.md#code-plume-cant-read). That goes for
- the rest of the file, and every proc, method and lambda body in it (a body
  runs when it is called, maybe later);
- the whole file when it has a `proc unknown`, a `namespace unknown`, or a proc,
  `rename` or alias with a computed name, or when another file it sees has any
  of these or of the above.

A `source` or `package require` that plume follows keeps the check going, and so
does a relative `source` it can't find (`source setup.tcl`: the file may be in
the run directory).

## `misspelled-proc`

**Severity:** warning. **Mode:** standard.

Reports a call of a command that nothing defines and whose name is one slip away
from a proc of the project, whether or not plume can tell that the file loads it:

```tcl
proc report_summary {design} {...}

report_sumary $top    ;# is one letter short of "report_summary"
```

A tool has commands that plume doesn't know, and a wrapper is often named almost
like the command it wraps. So the rule takes only a name that nobody can have
meant: the file writes it once, and it isn't a likely name of its own, as
`get_cells` is next to `get_cell`. [Misspelled
names](workspace.md#misspelled-names) has every condition.

**Stays quiet** beside a `proc unknown` or a proc with a computed name, but not
after a `source` that plume can't follow. A name that is closer to a built-in
Tcl command is [`unknown-command`](#unknown-command)'s.

**Configure:** if the name is a command of your tool, describe it in a
[signature file](signatures.md). A `noqa` of `unknown-command` covers this rule
too; `ignore = ["unknown-command"]` doesn't.

## `redefined-builtin`

**Severity:** warning. **Mode:** standard.

Reports a `proc` that replaces, for the whole interpreter, a Tcl built-in or a
command of a package that ships with Tcl (`proc unknown` too).

```tcl
proc lmap {varName items body} {...}    ;# Bad: replaces Tcl 8.6's lmap
```

**Stays quiet** for:
- a command that only your own [signature files](signatures.md) describe: those
  usually describe the procs your project defines;
- a conditional definition, such as a backport guarded by
  `if {[info commands lmap] eq {}} {...}` or by an early `return` before it
  (not one that `catch` takes, or a `return -code error`);
- a proc in a namespace (`namespace eval cfg {proc set {k v} {...}}` defines
  `cfg::set`);
- `msgcat::mcunknown`, which its manual page tells applications to redefine;
- a command that was renamed earlier in the file, the wrapping idiom:

  ```tcl
  rename exit __exit
  proc exit {{code 0}} {
      cleanup
      __exit $code
  }
  ```

A call at the top level of the file above such a `proc` still runs the
bundled command, and is checked as one.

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
is renamed between the two (`rename p p_orig`, the wrapping idiom).

## `dynamic-code`

**Severity:** warning. **Mode:** strict.

Reports a script argument that is a lone variable or command substitution:
its code is only known when it runs, so neither plume nor a reader can check it.

```tcl
set on_fail {log ERROR "failed"}
if {$count > 0} $on_fail               ;# Bad
if {$count > 0} {log ERROR "failed"}   ;# Good
```

**Stays quiet** for:
- scripts run at the global level, usually later (`after`, `fileevent`,
  `chan event`, `package ifneeded`, `uplevel #0`);
- a script built with `[list ...]`;
- a proc parameter passed on (`proc with_stage {body} {uplevel 1 $body}`):
  the script is checked where it is written;
- a quoted or mixed word (`"puts $x"`), which is `unbraced-body`'s.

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

**Severity:** warning. **Mode:** standard. **Fix:** unsafe, braces the
expression.

Reports an expression that isn't braced, for `expr` and the conditions of
`if`, `while`, and `for`, when it has a substitution (or several words with
braces or quotes among them). Tcl substitutes it once as a command argument
and again as an expression: that is slower, and a value holding expression
text is evaluated as an expression.

```tcl
set util [expr $used * 100.0 / $total]      ;# Bad
set util [expr {$used * 100.0 / $total}]    ;# Good
```

The fix changes the result where a variable holds expression text rather than a
value (`expr $a * 2` with `a` set to `"3 + 4"`), so review it there. It is
offered when Tcl accepts the braced expression and each substitution in it is a
whole operand. A single substitution (`expr $e`, `if $cond`, `expr [join $l +]`) gets
no fix: it most likely holds or builds expression text on purpose.

## `redundant-expr`

**Severity:** warning. **Mode:** standard. **Fix:** safe around an operator
other than `**`, else unsafe; replaces `[expr {x}]` with `(x)`.

Reports `[expr ...]` used as an operand of an expression, which can hold the
inner expression directly.

```tcl
if {[expr {abs($wns)}] > 0.05} {...}    ;# Bad
if {abs($wns) > 0.05} {...}             ;# Good
```

There is a fix when the inner `expr` has one braced, valid argument with no
backslash in it.

## `expr-syntax`

**Severity:** error. **Mode:** minimal.

Reports an expression Tcl can't evaluate: a missing operand, an unknown
operator, unbalanced parentheses, a bare name, a number with a leading zero
that isn't octal, or a string where an operator needs a number. It checks the
expressions of `expr`, `if`, `while`, `for`, and every other known command that
takes one, when they are braced or have nothing to substitute.

```tcl
if {[llength $argv] >} {...}    ;# missing operand
if {$month == 08} {...}         ;# invalid octal number "08"
while {i < 3} {incr i}          ;# invalid bareword "i"; did you mean "$i"?
expr 1 +                        ;# missing operand
expr {"a" + $x}                 ;# can't use non-numeric string as operand of "+"
if {$mode eq fast} {...}        ;# invalid bareword "fast"; a string needs quotes, and a variable a "$"
```

A boolean (`true`, `off`, or the start of one, such as `t`), `inf` and `nan` need
no quotes.

**Stays quiet** in a `catch`, and in the body of a `try` with an `on error` or
`trap` handler, except about an expression that doesn't parse.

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

gives two findings: `#` is a pattern with the body `most`, and `others` matches
only the string "others".

**Stays quiet** for a `#` pattern with a braced body (`#* {puts comment}`
with `-glob` is deliberate) and when the arm list isn't written out.

## `unknown-variable`

**Severity:** error, or warning for a misspelled name that plume can't be sure
of. **Mode:** standard; the errors in minimal too.

Reports a read of a variable that nothing sets, declares, or links, so the read
fails with `can't read "x": no such variable`. It checks three places.

**In a proc, method, or lambda body,** every variable, and a read of a local
after an `unset` of it that always runs:

```tcl
namespace eval cfg {
    variable verbose 0
    proc show {} {return $verbose}    ;# Bad: needs "variable verbose"
}
```

**In the global and namespace code of a file that other files source, or of a
package's file,** a global that no file the checked file [sees](workspace.md#what-each-file-sees)
sets:

```tcl
# flow/run.tcl
set run_dir [file join runs $design_name]
source scripts/setup.tcl

# scripts/setup.tcl
puts $rundir    ;# Bad: can't read "rundir": no such variable
```

**Everywhere else, misspelled names only.** A flow script that a tool runs, or
code with a computed `source` or an `eval $script`, may read variables that come
from somewhere plume can't see. There a name gets a warning when it is one slip
away from a variable that the same scope sets above it, or, in a body, from a
parameter or a linked variable:

```tcl
source $env(FLOW_SETUP)
set clock_period 2.0
create_clock -period $clock_perod clk    ;# did you mean "clock_period"?
```

`$::clock_perod` is compared in the same way with the globals that the file
sets, in a body too, and so is a global that a command reads (`set
::clock_perod`). Short words are left alone there: another file may set
`::data` next to this one's `::date`.

**Configure:** EDA tools set globals of their own (`synopsys_program_name`,
`search_path`, the variables your launch script sets). A global that the flow's
root script reads without setting counts as [set by the
tool](workspace.md#tool-globals-and-known-globals) for every file that script
loads. One that only a sourced file reads is reported: list it in
[`known-globals`](configuration.md#project-known-globals).

**Stays quiet** about any name:
- read after an `unset`, when a command plume doesn't know may run in between: it
  may set the variable again;
- that is one of Tcl's own globals (`env`, `argv`, `auto_path`, `tcl_platform`,
  `errorInfo`, ...), Tk's (`tk_version`, ...) or the `known-globals`, or a
  variable of another namespace (`$::other::v`);
- read inside a command whose expression asks `info exists` or `array exists`
  for it (`if {[info exists x]} {...}`, with all its branches), or for a
  computed name (`[info exists $name]`);
- read inside a `catch` or a `try` with an error handler, in global and
  namespace code (in a body, it is reported);
- that a call may set: a word that could be a variable name, passed to an unknown
  command, a proc of the file, `my`, or `next` (`redirect -variable rpt {...}`,
  `parse_proc_arguments -args $args opts`, `setit x`), and any name in braced
  code passed to such a command;
- in a method of a class whose `variable` declarations plume [can't all
  see](workspace.md#tcloo).

It reports **misspelled names only**:
- in global and namespace code: in a file nothing sources, and in any file that
  sees [code plume can't read](workspace.md#code-plume-cant-read), such as a
  computed `source`, a missing package, or an `eval` of a variable;
- in a whole body, when it has code that may create variables: `eval` or
  `uplevel` of a script that isn't braced, `dict with`, `source`, `info vars`, a
  computed variable name (`set $name`), a script argument plume can't read
  (`catch $body`, `if 1 $script`), a known command whose `{*}` or computed words
  may hide a variable name, or a call of a proc that [reaches into its caller's
  frame](workspace.md#procs), by itself or through what it calls;
- for the other variables read in a command that asks `info exists`, since a
  tool may set several together. In a body this holds only when nothing in it
  sets the variable that is asked for and a command plume doesn't know may have
  run before the test: it is above it, or anywhere in a loop around it.

The global code of a file sourced inside `namespace eval` gets warnings of
misspelled names only, and that of a file sourced from a proc body none, except
for `$::name`. In a body that calls a computed method (`$obj $method`,
`{*}$call`), a variable that some method sets in its caller under a literal name
counts as set.

A misspelling takes a name that nobody can have meant: the file writes it once,
and it doesn't look like a name of its own, as `corners` next to `corner`, or
`row_w` next to `row_h`, does. [Misspelled names](workspace.md#misspelled-names)
has every condition.

**Not checked:** the element of an array. `$cfg(efort)` gives no finding when the
script sets `cfg(effort)`, in any mode; only the array's name, `cfg`, is looked up.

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

To fix it, set a default first, or set the variable in every branch. These cover
a read:
- a parameter, or a write or link (`global`, `upvar`, `variable`) earlier in the
  same script or an enclosing one, also in a condition that always runs
  (`while {[gets $f line] >= 0} {...}`) and in a `for` start script;
- an `if` with an `else`, or a `switch` with a `default`, that writes it in every
  branch that doesn't leave (`return`, `error`, `break`, ...), and an
  `if 1 {...}`;
- a loop variable, in the loop's body; after the loop only for `foreach
  ... break` or a loop over literal lists that aren't empty;
- a `switch -matchvar` or `-indexvar` variable, in one of its bodies;
- a `regexp` match variable, only where the match must have succeeded: in the
  body of an `if`, `elseif`, or `while` whose condition is the call, alone or
  joined with `&&` (not `||`, `?` or a comparison), and in a later `&&` operand;
  in the `else` of `if {![regexp ...]}`, and after it when its body leaves or
  sets the variables.

A call of `scan` or `binary scan` covers nothing: it may set only some of its
variables.

**Stays quiet** wherever [`unknown-variable`](#unknown-variable) does, for all
reads inside a command whose expression calls `info exists`, for reads inside a
`catch` or a `try` with an error handler, and for class variables in methods.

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

**Stays quiet** for:
- loop variables, match variables (`regexp ... -> m`), `catch` results, and names
  starting with `_`;
- class variables, in whatever file plume sees them declared, and variables
  linked with `global`, `upvar`, or `variable`;
- a name that appears anywhere else in the body, as a bare word, as `$name` in
  braced text such as a `subst` template, or as `:name` or `@name`, which SQL
  reads (`db eval {SELECT * FROM t WHERE id = :id}`). In a body that calls a
  command plume doesn't know (`$stmt execute`), a `:name` or `@name` anywhere in
  the file counts, but not one in another file;
- a variable that the last command of the body writes with `set`, `append`,
  `lappend`, `incr`, `lset` or a `dict` subcommand: the body returns its value.
  When the last command is an `if`, `switch` or `try`, that goes for the last
  command of each branch (`if {$ok} {set text pass} else {set text fail}`);
- bodies with `eval`, `uplevel`, `subst`, or other code that may read any
  variable, such as a call of a proc that [reaches into its caller's
  frame](workspace.md#procs);
- a name that some `upvar` of a file it sees links from its caller, in a body
  that calls a command by a computed name (`$handler $x`), which may be that
  proc.

## `unused-parameter`

**Severity:** warning. **Mode:** strict.

Reports a proc, method, or lambda parameter that the body never uses. It is only
in `strict` because a parameter is often unused on purpose (a callback's fixed
signature).

```tcl
proc summary {unused} {puts "Summary"}
```

**Stays quiet** for `args`, names starting with `_`, and bodies that may
read any variable (`eval`, `uplevel`, ...).

## `missing-dollar`

**Severity:** warning. **Mode:** standard. **Fix:** unsafe, adds the `$`.

Reports a bare word that names a variable where the command takes a value,
in a proc, method, or lambda body. `llength cells` is the length of the
one-element list `cells`, not of the variable.

```tcl
proc count {cells} {
    return [llength cells]     ;# Bad: always 1
    return [llength $cells]    ;# Good
}
```

It checks only these value positions, where a literal name is almost never
meant: the list of `llength`, `lindex`, `lrange`, `lreverse`, `join`,
`lsort`, and `lsearch`; the string of `string length`; the increment of
`incr`; and the dictionary of `dict get|size|keys|values|exists`. A bare name in
an expression is [`expr-syntax`](#expr-syntax)'s.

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

**Stays quiet** for names ending in `name` or `var` (`set $varName 1`,
`$arr_name`), for positions that take a dynamic name on purpose (`global
$x`, `unset $x`, `info exists $x`), for reads (`[set $x]`), for the caller's
variable of `upvar` (`upvar 1 $name v`, the normal idiom), and for `upvar $v $v`.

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

```tcl
proc fmt {{digits 3} value} {...}    ;# Bad: digits must always be passed
proc fmt {value {digits 3}} {...}    ;# Good
```

Errors (Tcl refuses the definition): `too many fields in argument specifier
"a b c"`, `argument with no name`, `formal parameter "a(x)" is an array
element`, `formal parameter "a::b" is not a simple name`.

Warnings (accepted, but not what they look like):
- `"args" is only special as the last parameter`;
- `parameter "b" has no default but follows a parameter with one` (the
  default can never be used);
- `"args" can't have a default`;
- `duplicate parameter "a"`.

## `package-not-found`

**Severity:** warning. **Mode:** minimal.

Reports a `package require` that finds no package, or no version that
satisfies its requirements. Tcl fails there with `can't find package`.

```tcl
package require flowshapes     ;# Bad: package "flowshapes" can't be found in the workspace or on the package path
package require vendorlib 2.0  ;# Bad: package "vendorlib" has no version that satisfies 2.0 (found 1.4)
package require vendorlib 1.2  ;# Good: 1.4 satisfies 1.2
```

**Configure:** name the directories of packages outside the workspace in
[`package-paths`](configuration.md#project-package-paths). plume also searches
the workspace, `TCLLIBPATH`, the static `lappend auto_path` of workspace files,
and the default `auto_path` of [`tclsh`](configuration.md#project-tclsh): see
[finding packages](workspace.md#finding-packages).

**Stays quiet** for:
- a tried require (`catch {package require registry}`, `try {...} on error`), and
  a computed name or version;
- the packages that ship with Tcl, and the extensions that ship with its sources
  (`Tk`, `Thread`, `Itcl`, `sqlite3`, `tdbc`, `Ttrace`, and `registry` and `dde`
  on Windows);
- a package that a file it sees [provides itself](workspace.md#paths-and-packages)
  with `package provide`;
- every require in a file that sees an `auto_path` change plume can't read
  (`lappend auto_path $dir`);
- a file checked on its own (stdin without `--stdin-filename`).

## `source-not-found`

**Severity:** warning. **Mode:** minimal.

Reports a `source` of a file that doesn't exist, when plume knows the
path for certain: an absolute path, or one built from `[info script]` or a
`pkgIndex.tcl`'s `$dir`. A missing file that a `package ifneeded` script
names is reported at the script. Tcl fails with `couldn't read file`.

```tcl
source [file join [file dirname [info script]] corners.tcl]   ;# Bad when corners.tcl isn't there
```

**Stays quiet** for a relative path (`source scripts/setup.tcl`: Tcl reads it
against the run directory, which plume can't see), a computed one (`source $f`),
a `source` that may not run (in a `catch`, an `if {[file exists $f]}`, a proc
body or a callback), and a path under a directory plume can't read. See
[following `source`](workspace.md#following-source) and [the other
cases](workspace.md#paths-and-packages).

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

A package is reported only when something requires it later, so one that the tool
loads before your script runs never is.

**Stays quiet** for:
- calls that may not run once, right then: in a proc body, a callback
  (`after`), an `if`, a `catch`, a loop, or `uplevel`;
- a package that ships with Tcl, or a known extension (a tool may load it
  first), and a proc that the file itself, or more than one package,
  defines;
- a call after anything that may have loaded the package, in this file or in those
  that source it: any `package require` of it, even a tried or computed one, a
  file that requires it or belongs to it, or [code plume can't
  read](workspace.md#code-plume-cant-read);
- a file checked on its own.

## `unknown-method`

**Severity:** warning. **Mode:** minimal.

Reports a TclOO method call that the object's class can't answer: no
class of its hierarchy (the class, its mixins and superclasses, and
`oo::object`) has the method, or the call comes from outside the object
and the method isn't exported (its name doesn't start with a lowercase
letter, or a class `unexport`s it). Tcl fails with `unknown method`.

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

It checks `my m` in a method, `$o m` when every write of `o` is
`set o [C new …]` or `set o [C create name …]` of one class, and `obj m` after
`C create obj`. Classes and subclasses defined in other files count.

**Stays quiet** when it can't tell the object's class (`[self] m`, a parameter,
the result of a proc) or can't see the class whole, when the class has an
`unknown` method or methods come and go (`oo::objdefine`, `unexport` in an
`if`), and for every class when a file it sees has code plume can't read, such as
`source $::env(EXT)`. [The workspace](workspace.md#tcloo) has the whole list.

**Known limit:** a subclass in a repository plume doesn't read can't count. If
the only class that defines `step` is there, `my step` in its base class is
reported.
