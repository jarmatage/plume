# The language server

`plume server` is a language server: an editor starts it, sends it the files
you have open, and gets back the findings of [`plume check`](linter.md)
as you type, before you save, the formatting of
[`plume format`](formatter.md), quick fixes for the findings,
and hover, go to definition and symbols for procs, namespaces, commands,
variables, TclOO classes and methods, `source` and `package require`, and
finds the uses of a proc or variable, its callers and callees, renames it,
completes commands, subcommands, options, variables and methods, and shows
the signature of the call you are typing.

- [Starting it](#starting-it)
- [What it offers](#what-it-offers)
  - [Diagnostics](#diagnostics)
  - [Formatting](#formatting)
  - [Quick fixes](#quick-fixes)
  - [Hover](#hover)
  - [Go to definition](#go-to-definition)
  - [Symbols](#symbols)
  - [References and highlight](#references-and-highlight)
  - [Call hierarchy](#call-hierarchy)
  - [Rename](#rename)
  - [Completion](#completion)
  - [Signature help](#signature-help)
  - [Semantic tokens](#semantic-tokens)
- [The workspace folders](#the-workspace-folders)
- [Config errors](#config-errors)
- [Limits](#limits)

## Starting it

```sh
plume server
```

It speaks the Language Server Protocol on stdin and stdout, so it is the
editor that runs it. It takes no options, except that `--stdio`, which some
clients add, is accepted and ignored. Any LSP client works; in Neovim, for
example:

```lua
vim.api.nvim_create_autocmd("FileType", {
  pattern = "tcl",
  callback = function(args)
    vim.lsp.start({
      name = "plume",
      cmd = { "plume", "server" },
      root_dir = vim.fs.root(args.buf, { "plume.toml", ".git" }),
    })
  end,
})
```

The server exits with code `0` when the editor sends `shutdown` and then
`exit`, and with code `1` when its input ends without them. A message it
cannot read (one that isn't JSON-RPC, or isn't UTF-8) is skipped, with the
reason on stderr as `plume: error: ...`; a header it cannot read ends it
with code `1`, since nothing tells where the next message starts. A lone
UTF-16 surrogate in a message is read as U+FFFD, and a URI with a raw
space, `[` or non-ASCII character is answered under its percent-encoded
form.

## What it offers

Diagnostics, formatting, quick fixes, hover, go to definition, symbols,
references, highlight, call hierarchy, rename, completion, signature help and semantic tokens.
The server asks the editor for the whole text of a document on every change.

### Diagnostics

For each open document it publishes the findings that `plume check`,
given all the open files, would print for that file if the unsaved text of
every open document were saved: the same rules, messages and ranges, with
the rule name as the diagnostic's `code` and `plume` as its `source`. Each is an
error or a warning as its [rule](rules.md) says, as in the CLI's JSON
output. The settings are those of the file's `plume.toml`
(see [configuration](configuration.md)), so a rule you ignore there is not
published, and [`noqa` comments](rules.md#suppressing-findings) work as
they do in the CLI.

- **Only open documents get diagnostics.** The other files of the project
  are still read, for what the open ones see of them: see
  [the workspace](workspace.md).
- **A change on disk checks again, where the editor watches files.** When
  the editor lets the server ask it to watch files, the server does, and a
  saved `plume.toml`, `.gitignore`, user config or signature file, or a Tcl file that
  changed, appeared or went on disk (a `git checkout`, a save in another
  program), checks the open documents again without an edit of them. A
  change to a Tcl file that is open is ignored: the editor's text is what
  counts. So is a change to a file that [`exclude`](configuration.md#exclude)
  or [`.gitignore`](configuration.md#respect-gitignore) covers and that no
  check read, as tools write their output into directories you exclude; an
  ignored `pkgIndex.tcl` or `.tm`, which still provides its package, does
  check them. In an editor that doesn't watch files, a change
  shows two seconds after your next edit: see
  [When the server reads files from disk](#when-the-server-reads-files-from-disk).
- **Config is read again at every check.** A change to a `plume.toml`, the
  user config or a signature file applies from the next check on, as a new
  `plume check` would read it: a config that was changed, broken, repaired
  or deleted; there is nothing to restart. Where the editor didn't report
  the change, the next check applies it to the document you edit, and to
  everything after [the idle read](#when-the-server-reads-files-from-disk).
- **Unsaved text counts everywhere.** If `a.tcl` sources `b.tcl` and both
  are open, changing a proc's parameters in `b.tcl` changes the
  `command-args` findings in `a.tcl` at once. When you close `b.tcl`
  without saving, `a.tcl` is checked against the file on disk again, and
  the diagnostics of `b.tcl` are cleared.
- **An open document is checked like a file named on the command line:**
  even when [`exclude`](configuration.md#exclude) covers it or its
  extension isn't one of the [`extensions`](configuration.md#extensions).
- **The open documents are checked together,** like files named on one
  command line, so opening a file can change what another one sees: with
  `vendor/` excluded, a `package require` of a package under it is
  `package-not-found`, until you open that package's `pkgIndex.tcl`, which
  then is a file of the workspace. Opening a file of another project (a
  directory with its own `plume.toml`) adds that project in the same way.
- **A document that isn't a file** (a new, untitled buffer) is checked on
  its own, with the settings of the workspace folder, like
  `plume check -` without `--stdin-filename`.

The server waits until 100 ms pass without a change before it checks, so a
burst of keystrokes costs one check.

#### When the server reads files from disk

Most checks are incremental, so that the check after an edit costs little
however large the project is. It reads the documents you changed, opened or
closed, and the files the editor reported, and no others. It then looks
again at the documents that see one of them: the others keep their
diagnostics. An edit that changes what links the files (a `source`, a
`package require`, a `package ifneeded` or an `auto_path` addition) also
links the project again, from what the server holds.

A full check walks the project, reads every file and looks at every open
document. It happens:

- at the first check;
- after a change to a `plume.toml`, the user config or a signature file that
  the editor reports, and after the workspace folders change;
- when you open or close a file, or the editor reports one, that the last
  full check didn't find: a new, deleted or excluded file, or one of another
  project;
- when the open documents ask for other signature files, package paths or
  projects than before;
- when the idle read finds that something else than the text of a file of the
  project is different.

A full check costs about 0.3 s on a project of 700 files, and 0.7 s on one of
3,000 files and 75 MB. A request that arrives during it waits, and so does
one before a rename, which reads the files again first.

**The idle read** is what finds the changes nothing reported. Two seconds
after a check, when nothing has changed since, the server reads again what it
read and asks again what it asked: the configs, `.gitignore` and signature
files, the walk of the project, the text of each file (and of each ignored
file it looked in for packages), what is in the ignored directories, and whether the paths
it looked for are there. It does so in steps of about 10 ms and takes any
message of the editor between two of them, so an edit doesn't wait for it;
an edit stops it, and it starts over two seconds after that edit's check.
Only when something differs does a check follow, which publishes the
diagnostics that changed. A check that the idle read asked for isn't followed
by another idle read: a change made while it runs shows after your next edit.

Positions are sent in UTF-16 code units, which every client understands.

### Formatting

`textDocument/formatting` gives the edits that turn the document into what
[`plume format`](formatter.md) prints for it, with the
line length and the signature files of the file's `plume.toml`: a CRLF
document stays CRLF, a lone `\r` becomes `\n` and a missing final newline
is added, as in the CLI. The edits replace only the lines that change, so
the cursor, folds and marks elsewhere stay.

`textDocument/rangeFormatting` formats a selection: the smallest run of
whole commands and comments that covers the selected lines, laid out as
formatting the whole document would. The run grows until it shares no line
with anything else, so selecting a part of `a; b`, of a continued command or
of a one-line body formats all of it. Lines outside the run stay as they
are, line endings included, and a selection of blank lines changes nothing.

- A document that is already formatted gets no edits (`[]`).
- A document with a syntax error gets `null` and no message: the
  `syntax-error` is already a diagnostic, and `plume format` refuses the
  file too.
- A broken `plume.toml` or signature file gets `null`, and the message of
  [Config errors](#config-errors).
- The line length is the formatter's only setting, and it comes from
  `plume.toml`: the editor's tab size and the like have no effect.
- A document that isn't open gets `null`.

### Quick fixes

`textDocument/codeAction` gives, for the findings that the requested range
overlaps or touches, `quickfix` actions of two kinds; for each finding the
fix comes first. The findings are the server's own, whatever diagnostics
the editor sends along, and they are those of the text the editor has now:
a request that follows a change is answered after the check of that change,
not before it.

- **The fix of a finding.** One action for each finding that has a
  [fix](rules.md), titled with the fix's message and marked as the
  preferred action; its edits are those of the `fix` in `plume check
  --format json`, at the editor's positions. Once the editor applies it
  the finding is gone from the next diagnostics. A finding without a fix
  has no such action. A replacement that spans lines gets the first
  line ending of the document (`\r\n`, `\r` or `\n`), so a document with
  mixed endings can end up with one more kind in that span.
- **A `noqa` comment.** One action titled `Add "# noqa: <rule>"`, not
  preferred, that adds `;# noqa: <rule>` to the line the finding is on,
  appends ` # noqa: <rule>` to a comment that is there, or adds the rule to
  the `# noqa: ...` list that is there (`;# noqa: line-length, <rule>`).
  Where the line ends in `{`, `[` or `;` the comment goes straight after
  it, as `plume format` writes it (`proc f {a} {# noqa: unused-parameter`),
  and a formatted document stays formatted. The action is offered only
  where plume has shown that the comment works: it lints the changed text
  and offers the action only if that finding is gone and nothing else
  changed: no other finding goes or appears, so a comment that would also
  hide a second finding of the rule on the line is not offered. So there
  is none for a finding on a one-line `switch` arm, on a continuation inside
  brackets, in braced data, where the comment would make the line too long
  for the `line-length` rule if that is on, for a line that holds several
  commands separated by `;` (`plume format` puts each on a line of its own, and the comment would
  stay on the last), or for a `syntax-error` (which `noqa` can't suppress),
  nor in a document that has one.
  At most ten findings of one request are tried: asking for a whole
  document gives the `noqa` action of the first ten findings.

A client that asks for the kind `source`, `source.fixAll` or
`source.fixAll.plume` (`only`) also gets **Fix all safe fixes**, which makes
the whole document into what [`plume check --fix`](linter.md)
would write: every safe fix, again where one made room for another, and no
[unsafe](rules.md) one. By default that doesn't trim lines:
[`trailing-whitespace`](rules.md#trailing-whitespace) is only in `strict`, and
formatting the document trims them. There is none when nothing is safe to
fix, and none for a request without `only`, so it isn't in the list at the cursor. To run it
on save, in VS Code:

```json
"editor.codeActionsOnSave": { "source.fixAll.plume": "explicit" }
```

When the editor says it takes
`documentChanges` in a workspace edit, an action's edit names the version of
the text it was computed for, so an editor that has changed the document
since refuses it instead of applying it to other text; otherwise it is a
plain `changes` edit. A request for a document that isn't open gets `null`.

### Hover

`textDocument/hover` over a word answers with markdown and the word as its
range. Markdown is sent whatever the editor's `contentFormat` says: an
editor that shows plain text only shows the code fences as text.

- **A proc's name or a call of it** shows `proc ::ns::name {params}`, the
  parameters as Tcl lists them (`a {b 1} args`), and the comment block
  directly above the definition. The proc may be defined in another file of
  the workspace, or in a package outside it, found through
  [`package-paths`](configuration.md#project-package-paths). Where several definitions may run, each
  distinct one is shown, separated by a rule.
- **A variable** (its `$name`, or the name word of `set`, `global`,
  `variable`, `upvar`, `foreach`, `lappend` and the like) shows one line
  naming it: `parameter x of proc p, default 1`, `local variable x of proc
  p` (or of a method of a class, or of a lambda), `global variable x`,
  `namespace variable ::ns::x`, `variable x of class ::C`, or, for a link,
  `x, linked by global to ::x` (`variable`, `upvar #0`, `namespace upvar`,
  `my variable`; the target of an `upvar` of another level, or `upvar 0`, is "a variable of
  another frame").
  Under it comes a `tcl` block with the source lines, trimmed, where the
  variable is set, at most 5 and each once, then `(N more)`. A parameter
  shows its line alone, and a variable nothing sets shows no block.
- **A class** (the name in `oo::class create`, `oo::define`, `superclass`
  and `mixin`, and the class word of `C new` and `C create`) shows
  `oo::class create ::C { ... }` with its `superclass` and `mixin`, its
  constructor and each `method` and `forward`, then the comment block
  above its definition. A constructor with an empty body is no constructor
  and is left out.
- **A method** (`m` of `my m`, of `$o m` when `$o` is set only from `C new`
  or `C create`, of `obj m` when `obj` was made by `C create obj`, and the
  name word of a `method` or `forward` definition) shows
  `oo::define ::C method m {params}` and the comment block above it, or
  `forward m` for a forward. Where the call may run more than one method
  (the class's and a subclass's override), each distinct one is shown,
  separated by a rule.
- **A bundled command or subcommand** shows its synopsis and summary. Over
  the command word or a subcommand word of `string len $s` it is
  `string length`'s, the deepest one the call names.
- **The path of a `source`** shows the file it reads, and **the name of a
  `package require`** shows each version found with the index file that
  declares it. A package that ships with Tcl shows `<name>: ships with Tcl`.
- **Anything else shows nothing** (`null`): an unknown command, a computed
  command name (`$cmd`, `{*}$cmd`), a computed variable name (`$$n`,
  `set [f] 1`), a bare word of a command plume doesn't know (`foo a b`), a
  variable in the script of `uplevel 1`, an argument, a comment, a `source` of a
  file that doesn't exist, a package or version that can't be found. A
  command in a braced argument of an unknown command (`foreach_in_collection
  c $cells { helper $c }`) is read as the command it may be, so it shows the
  proc or bundled command it names.

Positions are those of the text the editor has: a hover right after a
change is answered after the check of that change, as a code action is.

### Go to definition

`textDocument/definition` over a call gives the name word of every
definition the call may run among the files the file sees: the one in the
file itself, in a file it sources, or in a package found through the
package path. It follows Tcl's lookup, so inside `namespace eval ns` a call
of `helper` goes to `::ns::helper`, else `::helper`, through a literal
`namespace path` and `namespace import` too. Definitions that disagree, or
that are conditional, are all given.

- **When no file the file sees defines the name,** and the call isn't a
  bundled command, it gives the procs of that name in the files of the
  workspace: a procs file that the tool loads (`innovus -init procs.tcl`)
  is connected by no `source`. A call of a bundled command never goes
  there, so an unrelated `proc puts` can't take over `puts`.
- **On a variable** it gives where it is declared or first set: the
  parameter in the `proc` line, the `variable` or `global` word that links
  it, every `set` of a global or namespace variable in the files the file
  sees (else in the workspace's own files, as for procs), and every
  `variable` declaration of a class variable, in the class's body and in
  `oo::define`. A link whose target nothing sets goes to the link word.
- **On a class** it gives the name word of each `oo::class create` of it in
  the files the file sees, else in the workspace's own files (a file the tool
  loads and nothing sources, as for procs).
- **On a method** it gives the name word of the definition that the call
  runs: the first class of the receiver's resolution order (mixins
  first, then the class, then its superclasses) that defines it, and
  the override of each subclass the file sees, whatever file it is in,
  package files included.
- **On the path of a `source`** it gives the file it reads, and **on the
  name of a `package require`** the files of the package.
- **A bundled command, an unknown one or a computed name** gives `null`.

A location in a document that is open has that document's URI and the
text in the editor; any other file is located in the text the last check
read, with a `file` URI.

### Symbols

`textDocument/documentSymbol` lists the `namespace eval` bodies with a
literal name, the `proc`s with a literal name and the classes of
`oo::class create` and `oo::define` with a literal name of the document,
nested as written. A class holds its `method` and `forward` definitions
(as methods, with their parameters as `detail`), its `constructor` and its
`destructor`; `oo::define C method m ...` in one command is a class with the
one member of the same range. The definitions of `oo::define C self`
belong to the class object and are no symbol of `C`. Nested as written: a proc in an `if` body at the top level is a top-level symbol,
and a proc in a proc is a child of it. Each has the whole command as its
range and its name word as its selection range, the name as written, and
for a proc its parameters as `detail`. An editor that says it can nest
(`hierarchicalDocumentSymbolSupport`) gets `DocumentSymbol`s; any other gets
`SymbolInformation`s, depth first, with the parent's name as
`containerName`. It reads the text of the document as it is now and runs no
check; a document that isn't open gets `null`, and a broken `plume.toml`
gets `null` and the message of [Config errors](#config-errors).

`workspace/symbol` lists the procs, classes and methods of the workspace's
own files whose name contains the query's characters in order, ignoring
case: a proc or class by its qualified name (without its leading `::`), a
method by its own name, with its class as `containerName`; an empty query
lists them all. Constructors are not listed. They come in path
order, then source order, at most 1000. Symbols of package files outside the
workspace's roots are not listed (tcllib alone has thousands): they are
reached through go to definition. It answers with no document open: the first
request reads the workspace folders, which takes as long as a check of them
reads (seconds for thousands of files), and from then on they are kept up to
date whatever is opened or closed. Without a workspace folder the answer is
`[]` until a document under a `plume.toml` is open.

### References and highlight

`textDocument/references` over a proc, a variable, a class or a method gives
every use of it in the workspace's own files: the definition (when the
request has `includeDeclaration`, which the editor sends), each call, each
read and write of a variable, and the words that link it (`global`,
`variable`, `upvar`, `namespace export` and `import`). It finds the
uses by reading the files that hold the name as a whole word, so it is fast
for a name few files hold, and a name in every file of a large workspace
takes a second or two. A proc is one name through every definition that may
run for it (the conditional variants of an `if`, the same proc in two files
the workspace builds), a global or namespace variable is one name through
every file, and a local or parameter is one name in its proc, method or
lambda. A word in a comment is no use. Locations come in path order, then
source order, in the text of the open documents and, for any other file,
in the text the last check read. For `foo::x` and `$x` the range is the name
part, `x`, as a rename replaces it.

`textDocument/documentHighlight` gives the uses in the document itself, with
the kind the editor shows: `Write` for a write of a variable, `Read` for a
read, and `Text` for the rest (definitions, calls, links, names in
`namespace export`). It reads that document only.

A bundled command, the path of a `source` and a package give `null`.

### Call hierarchy

`textDocument/prepareCallHierarchy` over a proc or a method gives one item per
definition that the word may run (two for a proc that an `if` defines twice).
An item is named by the proc's qualified name without its leading `::` (a
method by its own name, with its class as `detail`), has the kind `Function`
(`Method`, or `Constructor`), the parameters of a proc as `detail`, and the
name word as both its `range` and its `selectionRange`.

`callHierarchy/incomingCalls` gives each proc, method or file that calls the
definition, with the call words as `fromRanges`: callers in the workspace's own
files, in path order and then source order. A call at the top level of a file
(or in a lambda, `apply` or a callback script) is made by that proc, method or
file. A file is an item named by its path relative to the workspace folder, of
kind `File`, with the empty range at the start. `callHierarchy/outgoingCalls`
gives the procs and methods that the body of the item calls: one item per
definition, with the calls as `fromRanges`. It reads the body's possible
scripts, skips the nested `proc` and `method` definitions in it, and gives
no item for a bundled command.

The items carry no data: a request for the callers of an item finds the
definition again from the item's file and position, and a stale item (the
text changed since) gives `[]`.

### Rename

`textDocument/prepareRename` over a proc, a local, a parameter or a global or
namespace variable gives the range of its name (the tail of `foo::x`, and `x`
of `$x`) as the placeholder. `textDocument/rename` gives the edit that
replaces the name of every use, in the files of the workspace. The edit is
`documentChanges` (an open document with its version, any other file with
`null`) for an editor that takes those, and `changes` for any other. The
request runs the owed check first and reads the files on disk as they are now.

A rename that plume can't prove complete is refused, with the reason as the
message of the error (`RequestFailed`), and changes nothing:

- **A kind it doesn't rename:** a class, a class variable, a `my variable`
  link, a bundled command, a method `oo::objdefine` gives one object, and
  `destroy`, `unknown` and the other methods every object has: "plume renames
  only procs, methods and variables".
- **A new name Tcl can't read as the name:** a variable name is ASCII
  letters, digits and `_` (`$` reads no other character), a proc name is
  letters, digits, `_`, `-` and `.` and doesn't start with `-`, and a
  parameter is never renamed to or from `args`. A method keeps the case of
  its first letter, which says whether it is exported. The same name changes
  nothing.
- **A definition outside the workspace:** a proc or variable of a package
  found through the package path. Package files aren't edited.
- **A variable nothing sets:** the tool that runs the script may set it.
- **A use it can't tell:** a whole-word occurrence of a proc's or global's
  name that no word of a command names (`lsort -command f`, `rename f g`,
  `info procs f`, a string, `puts "f $x"`), and a bare word of a command it
  can't see into that may be the local. The message lists up to five places.
  A computed call (`$cmd`, `eval $s`) is not one by itself: the name has to
  be in the text somewhere to be called. A local whose proc may use variables
  by names plume can't see (`eval $s` in its body, a callee that `upvar`s
  into it) is refused at the proc.
- **A new name that is taken:** a bundled command, a proc or class of that
  name in a namespace of a renamed proc, a command a file calls by that name
  (it may be the tool's), or a variable of that name in the scope of a local or
  in a scope that links a global.
- **A `namespace export` or `import` pattern** (`*`, `?`, `[`) that matches
  the old name and not the new one: tclsh reads the pattern when the import
  runs.

**A method** is renamed with every definition of the name in its class
hierarchy (superclasses, subclasses and mixins, in every file of the
workspace), with its calls through `my`, `[self]`, a typed object and a named
one, and with its name in `export`, `unexport`, `filter`, `renamemethod`,
`deletemethod` and `forward ... my m`. It is refused, naming the places, when
some word may be a call plume can't prove (`$o m` of an object it can't type,
`[list $o m]`, `set cmd {my m}`), when part of the hierarchy can't be read, when
one object of it has a method of that name of its own, and when a global that
holds a typed receiver is set in more than one place. The new name is taken when
the hierarchy has an `unknown` method and some file uses the name. A name built
at run time (`my $prefix$x`, a name read from a file) isn't seen.

Renaming a local that `global` or `variable` links renames the global; one
that `upvar` links renames the alias only, and the other word of `upvar #0`
is the global's.

### Completion

`textDocument/completion` completes the name under the cursor. The editor
asks at the characters `$`, `:` and `-`, and wherever it likes besides.
Unlike the other requests it never waits for the check an edit owes: it reads
the text of the document as it is now, so the next completion sees an edit at
once, and the other files as the last check saw them. A document no check has
seen yet runs the check first, since it has no workspace without it.

**A command word** (the first word of a command in the file, in a body, in
`[...]`, or in a braced argument of a command plume can't see into) is
completed to the commands a call there may run, in this order:

1. the procs of the document and of the files it sees, each under the shortest
   name that runs it from where the cursor is (`f` inside the namespace,
   `ns::f`, `::ns::f`), with the doc comment above the proc;
2. the bundled commands and those of your own
   [signature files](signatures.md), with their synopsis, and the TclOO
   classes and the named objects (`C create obj`) the document sees;
3. last, the procs of the workspace's own files that the document doesn't
   see, since a procs file that a tool loads is connected by no `source`.

In the definition script of a class (`oo::class create C {...}`,
`oo::define C {...}`) the definition commands (`method`, `superclass`, ...)
come first, and they are offered nowhere else.

**The words after a command:**

- after a command that has subcommands, its subcommands (`string `, `info
  class `, `dict `), those of the deepest one named;
- a word that starts with `-`, the options the command still takes, without
  those the call already has (a repeatable one stays): `lsort -`, `switch -`,
  `regexp -`;
- after the condition of an `if` its `then`, after a body its `elseif` and
  `else`; after the body of a `try` or a clause its `on`, `trap` and
  `finally`;
- a word that names a variable (`set`, `incr`, `lappend`, `unset`, `info
  exists`, ...), the variables below.

**Variables**, after `$` or `${` and in the words above:

- in a proc, a method or a lambda: its parameters, and every name it sets or
  links anywhere in its body, and in a method the variables its class
  declares;
- at the top level and in `namespace eval`: the global variables, and that
  namespace's, that the document and the files it sees set, then Tcl's own
  globals and the [`known-globals`](configuration.md#project-known-globals);
- after `$::`, the qualified names; after `global`, the global variables, and
  after `variable`, the namespace's, or in a method those the class
  declares;
- as the other name of `upvar #0`, the global variables.

The name being typed is never offered because of itself (`set fo|` doesn't
offer `fo`), and a script that runs somewhere plume can't see
(`uplevel 1 {...}`) offers none.

**Packages and files:**

- after `package require`, the packages the workspace's last check read an
  index of, Tcl's own and the common ones plume knows by name;
- after `source`, the workspace's own `.tcl` and `.tm` files and the
  directories that hold them, one segment at a time, beside the document first
  and then from its workspace root; and the same in `[file join [file dirname
  [info script]] ...]`. Nothing is listed from the disk, and a name that would
  need quoting is left out.

**Methods:** after `my` in a method, every method of the class's resolution
order, exported or not, then the methods every object has (`destroy`, `eval`,
`unknown`, `variable`, `varname`); after `$o` where plume knows the class (it
comes from `C new` or `C create`) and after an object made by `C create obj`,
the exported methods and `destroy` (with those an `oo::objdefine` gave the
named object), and so after `[self]`; after a class name, `create`, `new` and
`destroy`. After `self` in a method, its subcommands.

Each item replaces the typed part of the name, from where the name starts to
the cursor, and starts with what is typed (case matters). It has a kind, a
detail (the synopsis, the parameter list, or what the variable is) and the
doc comment or summary as its documentation. They come in the order above,
then by name (`sortText`); the answer holds at most 1000 items and is
`isIncomplete` when it was cut, so the editor asks again as you type. A
comment, a braced word of data, a quoted word outside its substitutions and a
document that isn't open give `null`.

### Signature help

`textDocument/signatureHelp` shows what the call under the cursor takes and
marks the parameter the cursor is on. The editor asks at a space, and wherever
it likes besides. Like completion, it reads the text as it is now and does not
wait for the check an edit owes.

- A bundled command, or one of your own [signature files](signatures.md), shows
  the line of its synopsis that fits the words typed, as hover does, with its
  summary.
- A proc, a method or a constructor shows its parameters as `wrong # args`
  prints them (`p a ?b? ?arg ...?`), with its doc comment. Methods are those
  [go to definition](#go-to-definition) finds: `my m`, `$o m` of a class plume
  knows, `C new`, `C create`, `next`.

The call is the innermost command whose own words hold the cursor, in `[...]`,
in a body or in a braced argument of a command plume can't see into. There is
none in the command word, between the commands of a body, in a comment or for a
command plume knows nothing of. No parameter is marked when the synopsis names
none for the word, as for the words of a repeated `key value` pair in some
commands.

### Semantic tokens

`textDocument/semanticTokens/full` and `/range` give each name the kind plume
resolves it to, and mark the real comments, so that an editor colours what a
grammar can't tell in Tcl: a `#` that starts no comment, a call of a proc of
another file, a braced word that is a script. Strings, numbers, operators and
braced data are left to the editor's grammar, as is every name plume doesn't
resolve.

| Token type | What it is on |
| --- | --- |
| `function` | a proc; with `defaultLibrary`, a bundled command or one of your signature files |
| `method` | a method; with `defaultLibrary`, a subcommand, `new`, `create` and `destroy` |
| `class` | a TclOO class |
| `parameter` | a parameter of a proc, method or lambda, where it is declared and used |
| `variable` | any other variable, and a command made by `create` |
| `namespace` | a namespace, and the `ns::` of a qualified name |
| `property` | an option |
| `keyword` | a command that steers control or makes names (`if`, `proc`, `global`, `oo::class`, ...), and a clause word (`else`, `trap`) |
| `comment` | a comment, one token for each line of a continued one |

The modifiers are `definition`, `modification` (the word writes or unsets the
variable) and `defaultLibrary`. There is no delta request.

Like completion the answer is read from the text as it is now and the other
files as the last check saw them. For an editor that supports
`workspace/semanticTokens/refresh` it never waits for a check, and the editor
is told to ask again after a check that may have changed what other files
give. For another editor, a document no check has seen runs the check first.

## The workspace folders

The server behaves like `plume check` run in a workspace folder the editor
sends, wherever the server process itself was started:

- a file under a `plume.toml` has that config's directory as its
  [workspace root](workspace.md#the-workspace-root), as in the CLI;
- a file with no `plume.toml` above it has as its root the innermost
  workspace folder that holds it, and the user config as its settings, as
  `plume check` run in that folder gives;
- a file that is in no folder has the first folder as its root.

Every folder is a root of the one workspace, so the open documents of all
of them are checked together, and hover, references, rename and workspace
symbols span them. A place in a message is named relative to the folder
that holds it. The server follows folders that the editor adds or removes
while it runs (`workspace/didChangeWorkspaceFolders`); removing the last one
gives what no folder gives, below.

The first folder is also the directory the server reads a few things
against: a document that isn't a file, a relative `TCLLIBPATH` entry and a
[`tclsh`](configuration.md#project-tclsh) setting with a `/` in it. The
`tclsh` that plume asks for the installed packages is looked up on the
server's own `PATH`, and a `.` or an empty entry there means the directory
the server was started in. Opening a folder never runs a `tclsh` that lies in
it.

When the editor sends no folder (a single file opened on its own), a file
with no `plume.toml` above it is checked alone: no other file is read, and
the cross-file checks stay quiet. plume doesn't walk your home directory
because an editor opened one file in it. A file under a `plume.toml`
still gets its project.

## Config errors

A broken `plume.toml` or signature file is not a finding. The server shows
its message in the editor (`window/showMessage`), with the text
`plume check` prints after `plume: error: `, when it appears, and publishes
no diagnostics for the files that config governs. A broken user config
governs every file. The message isn't repeated while the config stays
broken, and it is shown again if the config is repaired and then broken
again. Repairing a config shows nothing. The warning about an ignored
[`tclsh`](configuration.md#project-tclsh) is shown the same way and stops
nothing.

## Limits

- **A request waits for the check that is running.** The server is one
  thread: a format or code action request is answered after the check in
  progress, and a code action after the one that is owed too. That includes
  the check that follows an idle read which found a change.
- **The server keeps the text of every file it read**, since references and
  navigation answer from it, so its memory grows with the project: at its
  peak 1.8 GB on a tree of 74 MB that holds a 27 MB file. `exclude` what you
  don't need checked.
- **Definitions are best effort.** A call gives the procs Tcl's lookup
  may run among the files the file sees; code plume can't read (a computed
  `namespace path`, a command made by `interp alias`, a `rename`) can still
  make another command run. A document that isn't a file, or that is
  outside any workspace, navigates only within itself: `source` and
  `package require` lead nowhere.
- **A variable word at namespace level is a best guess.** In `namespace eval
  ns { set y 2 }` Tcl writes `::ns::y`, or `::y` when that already exists
  when the command runs. plume names `::y` when the same file sets it at its
  top level before, unconditionally, and nothing has declared `::ns::y`
  (`variable y`); otherwise `::ns::y`. When only another file sets `::y`,
  the order isn't known, and a rename of either name is refused with the
  place. A braced argument of a
  command plume can't see into (an unknown command or a proc) is read as a
  script in the scope of that command, except inside the `proc`, `method`,
  `uplevel`, `namespace` and similar commands of that script. A `global` in
  such a script links the names of the proc it is in, for navigation only. A method call
  on an object that an `oo::objdefine` may have changed gives `null`.
- **A rename can't see what runs outside the workspace.** A tool that reads a
  renamed global by name, or calls a renamed proc by name from a file the
  workspace doesn't hold, still uses the old name. References and rename
  don't follow a call of a method on an object whose class isn't known
  (`$o m` where `$o` comes from anywhere but `C new` or `C create`), so a
  method is renamed only when there is none of its name. Classes and class
  variables aren't renamed. A string that holds a local's name doesn't
  stop its rename, as a bare word of a command it can't see into does.
  A braced script that a command plume can't see into may run later, at the
  global level. A rename of a local that such a script uses is refused,
  naming the places, when the script belongs to `bind` or follows an option
  that ends in `command` (`button -command`, `-yscrollcommand`); any other
  (`foreach_in_collection c $l {puts $x}`) is read in the proc's scope and
  renamed with the local. A [signature file](signatures.md) that declares a
  project's own command with `context = "global"` settles it.
- **Some of TclOO and variables stay unnavigated.** The caller's variable of
  `upvar 1` leads nowhere: the link word is all it gives. A
  method call on a receiver that isn't typed (`$o m` where `$o` comes from
  anywhere but `C new` or `C create`) gives `null`.
- **Completion has its limits.** The other files are as the last check saw
  them: a `source` or `package require` typed a second ago brings the procs of
  files the workspace already holds, and a package outside it that nothing
  required yet brings none until the check, so its `pkg::` commands aren't
  offered before something requires it. It offers no snippets, and the
  caller's variables after `upvar 1` aren't offered, and nothing is after
  `next`, whose words are values. A
  method of an object plume can't type (`$o m` where `$o` comes from
  anywhere but `C new` or `C create`) completes to nothing.
- **An editor that registers no file watchers sees a change on disk two
  seconds after your next edit.** Neovim on Linux is one: its client doesn't
  let a server register watchers there. After a `git checkout`, a save in
  another program or a changed `plume.toml`, the diagnostics are stale until
  you change an open document and pause, or rename something.
- **A watcher may miss a deleted folder.** An editor can report it as the
  folder alone, or not at all, so the same two seconds after your next edit
  apply.
- **An editor without relative patterns watches fewer files.** One that
  registers watchers but takes only plain globs is asked for `plume.toml` and
  the Tcl files of its folders; a changed user config or signature file waits
  in the same way.
- **A file created in an excluded directory isn't watched.** A change
  to a file that [`exclude`](configuration.md#exclude) covers is ignored
  unless a check read it, so a `source` that looked for a file there and
  found none stays `source-not-found` until the idle read after your next
  edit.
- **Paths are Unix-style.** A document whose URI isn't a `file` URI on
  this machine is checked as a document that isn't a file.
