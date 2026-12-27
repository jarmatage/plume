# Signature files

Tcl has no fixed grammar. Whether `{…}` is a script, an expression or plain
data depends on the command that receives it. plume decides this from
**command signatures**: TOML descriptions of each command's arguments.

plume ships signatures for every Tcl 8.6 built-in, TclOO, and the packages
distributed with Tcl (`http`, `msgcat`, `tcltest`, `platform`, `opt`). It
doesn't know Innovus or Fusion Compiler commands, or your own procs. For a
command it doesn't know, plume treats every argument as a plain value:

- `plume check` doesn't look inside its braced arguments, so a missing `]` in a
  `foreach_in_collection` body goes unreported.
- `plume format` leaves its braced arguments byte for byte, so the body isn't
  re-indented.

A signature file fixes that for the commands you care about.

## Using a signature file

Pass it with `--signatures`, to either command:

```sh
plume check  --signatures sigs/eda.toml flow/
plume format --signatures sigs/eda.toml flow/
```

- `--signatures` can be given more than once. Files load in order, after the
  bundled signatures. Loading is cheap: a file of 5,000 commands (540 KB)
  adds about 0.03 s to a run.
- A signature **replaces** any earlier one with the same name, bundled or from
  an earlier file. It isn't merged with it. Within one file, a name may appear
  only once.
- A bad file stops the run with exit code 2, naming the file and line:

  ```
  plume: error: sigs/eda.toml:12: unknown variant `scirpt`, expected one of `value`, `script`, …
  ```

The file list can also live in `plume.toml`, as the
[`[project]` `signatures`](configuration.md#project-signatures) key, with paths
relative to that file:

```toml
[project]
signatures = ["sigs/eda.toml"]
```

The files of `--signatures` load after those.

## Worked example: EDA body-taking commands

Both of these take a script, which plume can't know without help:

```tcl
foreach_in_collection cell [get_cells -hier *] {
    puts [get_object_name $cell]
}
redirect -append -file timing.rpt {
    report_timing -max_paths 10
}
redirect -variable rpt {report_qor}
```

`sigs/eda.toml`:

```toml
[[command]]
name = "foreach_in_collection"
synopsis = "foreach_in_collection itr collection body"
summary = "Run body once for each object in a collection"
args = [
  { name = "itr", kind = "var", access = "write" },
  { name = "collection" },
  { name = "body", kind = "script" },
]

# redirect ?-append? ?-tee? ?-file | -variable? target command
# The target is a variable name with -variable and a file name otherwise,
# so there are two forms. plume uses the first one the call matches.
[[command]]
name = "redirect"
synopsis = "redirect ?-append? ?-tee? ?-file|-variable? target command"
summary = "Send the output of a command to a file or a variable"

[[command.form]]
options = [
  { name = "-append" },
  { name = "-tee" },
  { name = "-variable", required = true },
]
args = [
  { name = "target", kind = "var", access = "write" },
  { name = "command", kind = "script" },
]

[[command.form]]
options = [
  { name = "-append" },
  { name = "-tee" },
  { name = "-file" },
]
args = [
  { name = "target" },
  { name = "command", kind = "script" },
]
```

The `redirect` stub follows the Fusion Compiler synopsis. Check `man redirect`
in your tool and adjust the options to match.

With this file, `plume format` re-indents the `foreach_in_collection` body and
both `redirect` scripts, and `plume check` reports syntax errors inside them.
A call that matches no form, such as `redirect -bogus x {…}`, or
`redirect rpt {…} -append` (options after the positional arguments), is
reported by [`command-args`](rules.md#command-args), and plume doesn't treat
its arguments as code.

## Vendor shells that extend built-ins

EDA shells add options to some Tcl built-ins. A signature in your file
replaces the bundled one with the same name, so you can describe your
tool's version. The bundled `source` already accepts any options, because
Synopsys shells add `-echo` and `-verbose`; this stub checks them instead:

```toml
[[command]]
name = "source"
synopsis = "source ?-echo? ?-verbose? ?-encoding name? fileName"
summary = "Evaluate a file as a Tcl script"
options = [
  { name = "-echo" },
  { name = "-verbose" },
  { name = "-encoding", value = "value" },
]
args = [{ name = "fileName" }]
```

Check `man source` in your tool and list every option it takes: with this
stub, `command-args` reports any other option as an error.

## Reference

A file is a list of `[[command]]` tables. Unknown keys are errors.

```toml
[[command]]
name = "regexp"            # required; namespaced names like "oo::define::method"; no leading "::"
synopsis = "regexp ?switches? exp string ?matchVar? ?subMatchVar ...?"   # optional, for hover
summary = "Match a regular expression against a string"                  # optional
end-of-options = true      # "--" ends the options (default false)
options-after = 0          # positional args that come before the options (default 0)
options = [
  { name = "-nocase" },                                    # a flag
  { name = "-start", value = "value" },                    # takes a value; "value" holds its kind
  { name = "-var", value = "var", access = "write" },
  { name = "-file", value = "value", required = true, repeatable = true },
]
args = [
  { name = "exp" },                                        # kind defaults to "value"
  { name = "string" },
  { name = "matchVar", kind = "var", access = "write", optional = true },
  { name = "subMatchVar", kind = "var", access = "write", variadic = true },
]
```

(This illustrates every key; the bundled `regexp` signature is different. The
bundled files in
[`crates/plume-signatures/data/`](../crates/plume-signatures/data/) are real
examples.)

### Command keys

| Key | Meaning |
|---|---|
| `name` | Required. The command name, without a leading `::`. A call written `::name` still matches. Commands for TclOO definition scripts are named `oo::define::NAME` or `oo::objdefine::NAME`. |
| `synopsis`, `summary` | Optional text, for editor hover. |
| `end-of-options`, `options-after`, `options`, `args` | A single form (see below). |
| `form` | Alternative forms, as `[[command.form]]` tables. |
| `subcommand` | Subcommands, as `[[command.subcommand]]` tables. |
| `default-subcommand` | The subcommand a call binds as when it has no subcommand word (see Subcommands). |
| `exact` | Subcommands only: the name matches in full, never by prefix (see Subcommands). |
| `handler` | A built-in Rust handler. |

A command has **at most one body**: the inline form keys, `form`, `subcommand`
or `handler`. Mixing them is an error. A command with no body takes no
arguments.

### Forms

A form is `end-of-options`, `options-after`, `options` and `args`. With
`[[command.form]]` tables, plume tries the forms in order and uses the first
that matches the call.

- `options-after = N`: the first N `args` come before the options, as in
  `clock format timeVal ?-format fmt? …` (N = 1) or
  `tcltest::test name description ?-body script? …` (N = 2). Those N args
  must be required (not `optional` or `variadic`).
- `end-of-options = true`: a `--` word ends the options. Without it, `--` is
  an ordinary value.

### Subcommands

`[[command.subcommand]]` tables have the same keys as a command (a `name`, then
at most one body), nested to any depth. For a team's own `flow` ensemble:

```toml
[[command]]
name = "flow"

[[command.subcommand]]
name = "step"
args = [{ name = "name" }, { name = "body", kind = "script" }]

[[command.subcommand]]
name = "run"
args = [{ name = "steps", variadic = true }]
```

Subcommand names must be unique within their command, and `subcommand` can't
be an empty list (nor can `form`).

Tcl matches most subcommand words by unique prefix, but a few ensembles want
the full word. Mark those subcommands `exact = true`: the word must then equal
the name, so `ad` is an unknown subcommand rather than an abbreviation of
`add`. `exact` is only allowed on subcommands, not on top-level commands.

Some commands run a default subcommand when you give no subcommand word.
`default-subcommand` names it; a call with no word binds as that subcommand
with no arguments (and is an error if that subcommand needs some). The name
must be one of the command's subcommands:

```toml
[[command]]
name = "history"
default-subcommand = "info"

[[command.subcommand]]
name = "info"
args = [{ name = "count", optional = true }]

[[command.subcommand]]
name = "add"
exact = true
args = [{ name = "command" }, { name = "exec", optional = true }]
```

### Options

| Key | Meaning |
|---|---|
| `name` | Required. Starts with `-`. Unique within the form. |
| `exact` | The option matches in full only, never by prefix (default `false`). |
| `value` | The option takes the next word, of this kind. Without it, the option is a flag. |
| `access`, `creates`, `context`, `choices`, `exact-choices`, `noun` | As for args, applied to the value. Allowed only with `value`. |
| `required` | The call must give this option (default `false`). |
| `repeatable` | The option may be given more than once (default `false`). Not enforced yet: a repeated option is accepted either way. |

### Args

| Key | Meaning |
|---|---|
| `name` | Required. Used in messages and hover. |
| `kind` | One of the kinds below. Default `value`. |
| `optional` | The arg may be left out. |
| `variadic` | The arg takes zero or more words. At most one per form; required args may follow it. |
| `access`, `creates`, `context`, `choices`, `exact-choices`, `noun` | See below. |

An arg can't be both `optional` and `variadic`.

### Kinds

| Kind | The word is | What plume does with it today |
|---|---|---|
| `value` | plain data | nothing |
| `script` | a Tcl script | parses, checks and formats it |
| `expr` | an `expr` expression | parses, checks and spaces it |
| `var` | a variable name | follows the variable in the variable checks |
| `var-list` | a list of variable names, like `foreach`'s | parses it as a list, and follows each variable |
| `param-list` | a `proc` parameter list | parses it as a parameter list |
| `lambda` | an `apply` lambda, `{params body ?namespace?}` | parses and formats the body |
| `switch-arms` | a braced `switch` pattern/body list | parses and formats the bodies |
| `oo-define` | a TclOO class definition script | like `script`, with `oo::define::` commands |
| `oo-objdefine` | a TclOO object definition script | like `script`, with `oo::objdefine::` commands |
| `package-name`, `package-version` | a package name or version | nothing; the package checks read `package require` |

The kinds under [Checked literals](#checked-literals) are plain data too, but
say what a literal must look like.

Only braced words are parsed as code. `foreach_in_collection c $cells $body`
leaves `$body` alone.

### Checked literals

These kinds are plain data to the parser and the formatter. In addition,
[`command-args`](rules.md#command-args) reports a literal word that can't be
what the kind says, with the message Tcl gives. A word with a substitution is
never judged.

| Kind | A literal must be |
|---|---|
| `integer` | an integer of any size, as Tcl 8.6 reads one: `5`, `-0x1F`, `0b101`, `{ 5 }`; `08` is a bad octal number |
| `index` | a list or string index: `3`, `end`, `end-1`, `1+2` |
| `index-list` | an index, or a list of the indexes of nested lists, as for `lindex` and `lsort -index` |
| `boolean` | a boolean word (`true`, `no`, `on`, ...), a unique prefix of one, or a number |
| `dict` | a dictionary |
| `even-list` | a list with an even number of elements, as for `array set` |
| `char-map` | the mapping of `string map`: an `even-list` with its own message |
| `choice` | one of `choices` |
| `keyword` | one of `choices`, or the call doesn't have this form (args only) |
| `access-mode` | an access mode of `open`: `r+`, `wb`, `{RDWR CREAT}` |
| `completion-code` | a code of `return -code`: `ok`, `error`, `return`, `break`, `continue` or an integer |
| `return-options` | the words of `return` (variadic args only); the values of `-code` and `-level` are checked |
| `channel-options` | the option names and values of `fconfigure` (variadic args only); the values of those that every channel has are checked, and slips of their names |
| `format-string` | a format string of `format` that the words after it fit (args only) |
| `regexp` | a regular expression whose parentheses, brackets and quantifiers fit |
| `encoding` | not a common misnomer of an encoding, such as `utf8` or `latin1` |
| `sort-list` | the list of `lsort`: numbers, when the call has `-integer` or `-real` (args only) |
| `scan-format` | a format string of `scan` that the variables after it fit (args only) |

`choice` and `keyword` need `choices`, a list of words that no other kind
allows:

```toml
[[command]]
name = "set_analysis_mode"
options = [
  { name = "-type", value = "choice", choices = ["setup", "hold"], noun = "analysis type" },
]
args = [{ name = "corner", kind = "choice", choices = ["slow", "fast"], exact-choices = true }]
```

- A word may be a unique prefix of a choice (`-type s`), as in most of Tcl's
  own commands. With `exact-choices = true` it must be written in full.
- `noun` (only for `choice`) is what the message calls the word: `bad analysis
  type "x": must be setup or hold`. It defaults to the arg's name, and to
  `value` for an option.

A `choice` that is wrong is reported. A `keyword` that is wrong makes plume
try the next form instead, and the call has the wrong arguments when no form
is left. That is how `puts` tells its old form, `puts channelId string
nonewline`, from a call with one word too many.

A kind that is stricter than the command reports working calls. Leave the
kind out when the tool takes more than the manual says.

### Variable access

`var` and `var-list` need `access`, which no other kind allows:

| `access` | The command… |
|---|---|
| `read` | reads the variable |
| `write` | sets it |
| `readwrite` | reads and sets it, like `incr` |
| `name` | only names it, like `info exists` |

`creates` (a bool, also only for `var` and `var-list`) says whether the command
can create the variable. It defaults to `true` for `write` and `readwrite`, and
`false` otherwise.

The variable rules, such as
[`unknown-variable`](rules.md#unknown-variable) and
[`unused-variable`](rules.md#unused-variable), take a call's reads and writes
from these.

### Script context

`context` says where a `script` runs. It's allowed only with `kind = "script"`
(or `value = "script"` on an option):

| `context` | The script runs… | Like |
|---|---|---|
| `same` (default) | in the caller's scope | `if`, `catch` |
| `global` | at global level | `after`, `fileevent` |
| `namespace` | in a namespace | `namespace eval` |
| `proc` | in a new procedure scope | `proc` body |
| `caller` | in the caller's caller | `uplevel 1` |

Every context is parsed and formatted the same way. The variable checks use it
to decide which scope the script's variables belong to.

### Handlers

Some built-ins are too irregular for data. `handler` names the Rust code that
binds them: `if`, `switch`, `try`, `foreach`, `lmap`, `variable`, `upvar`,
`namespace-upvar`, `uplevel`, `dict-update`, `dict-filter`, `after`, `oo-define`, `oo-objdefine`,
`oo-define-self`. You can point a wrapper at one; this makes `my_if` parse
exactly like `if`:

```toml
[[command]]
name = "my_if"
handler = "if"
```

`namespace-upvar` binds `namespace upvar`: the namespace, then zero or more
pairs of a namespace variable and the local variable that links to it. It
belongs on the `upvar` subcommand of a `namespace` command:

```toml
[[command]]
name = "my_namespace"

[[command.subcommand]]
name = "upvar"
handler = "namespace-upvar"
```

## How a call is matched

plume binds a call's words to a signature the way Tcl's own commands parse
their arguments:

- Subcommand and option names match exactly, or by a unique prefix, as in
  `string len` or `lsort -dict`. Names marked `exact` match in full only.
- Options are read left to right until a word isn't an option, or until only
  the words the required args need are left. So `puts -nonewline` writes the
  string `-nonewline`.
- Options come before the positional args (after the first `options-after`
  of them), as in Tcl's built-ins. Many EDA commands also take options after
  their positional args; a call written that way doesn't match.
- An option is `-` followed by a letter. `-1`, `-` and `--` are values (except
  `--` with `end-of-options`).
- When a word plume can't read statically sits where an option could be
  (`lsort $opts $list`), plume abstains unless the word count alone settles
  the call. Any `{*}` expansion makes it abstain.

If a call doesn't match (an unknown option, too few or too many words, or a
missing `required` option), [`command-args`](rules.md#command-args) reports it, so
a signature that is stricter than the command reports working calls. plume treats
the arguments of such a call as plain values, exactly as for an unknown command,
and so it does, without a finding, when it abstains.

A signature that is wrong the other way changes your code. If it marks a data
argument as `script` or `expr`, `plume format` re-indents and respaces that
data as code. Only give those kinds to arguments the command really evaluates.
