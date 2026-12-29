# The language server

`plume server` brings plume to an editor. The editor starts it, sends it the
files you have open, and gets back the findings of [`plume check`](linter.md) as
you type, before you save.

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
- [When the server reads files from disk](#when-the-server-reads-files-from-disk)
- [Protocol details](#protocol-details)
- [Limits](#limits)

## Starting it

```sh
plume server
```

It speaks the Language Server Protocol on stdin and stdout, so it is the
editor that runs it, and any LSP client works. It takes no options (`--stdio`,
which some clients add, is accepted and ignored).

In VS Code, install [plume for Tcl](https://marketplace.visualstudio.com/items?itemName=jarmatage.plume-tcl).
It brings its own `plume`, for Linux on `x86_64`: a local desktop, WSL or
Remote-SSH.

In Neovim:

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

The settings are those of the project's [`plume.toml`](configuration.md). Put one
at the top of each repository, even an empty one: it marks the project whose
files plume reads together.

To apply the safe fixes when you save, have the editor run the code action
`source.fixAll.plume`. In the settings of VS Code, with plume for Tcl:

```json
"[tcl]": {
  "editor.codeActionsOnSave": { "source.fixAll.plume": "explicit" }
}
```

## What it offers

| Feature | What you get |
| --- | --- |
| [Diagnostics](#diagnostics) | the findings of `plume check`, as you type |
| [Formatting](#formatting) | `plume format`, for the document or a selection |
| [Quick fixes](#quick-fixes) | the fix of a finding, a `noqa` comment, or every safe fix |
| [Hover](#hover) | a proc's parameters and comment, a command's synopsis, where a variable is set |
| [Go to definition](#go-to-definition) | procs, variables, classes, methods, sourced files and packages, across files |
| [Symbols](#symbols) | the outline of a document, and a search of the workspace |
| [References and highlight](#references-and-highlight) | every use of a proc, variable, class or method |
| [Call hierarchy](#call-hierarchy) | what calls a proc, and what it calls |
| [Rename](#rename) | procs, methods and variables in every file, or a refusal with the reason |
| [Completion](#completion) | commands, subcommands, options, variables, packages, files and methods |
| [Signature help](#signature-help) | the parameters of the call you are typing |
| [Semantic tokens](#semantic-tokens) | colours for what a name is |

### Diagnostics

Each open document gets the findings that `plume check`, given all the open
files, would print for it if their unsaved text were saved. The rules, the
messages and the severities are the same, and so are the settings: a rule you
ignore in `plume.toml` isn't shown, and [`noqa`
comments](rules.md#suppressing-findings) work. The check runs once 100 ms pass
without a change.

- **Only open documents get diagnostics.** The other files of the project
  are still read, for what the open ones [see of them](workspace.md).
- **Unsaved text counts everywhere.** If `a.tcl` sources `b.tcl` and both
  are open, changing a proc's parameters in `b.tcl` changes the
  `command-args` findings in `a.tcl` at once. When you close `b.tcl` without
  saving, the file on disk counts again.
- **Changes on disk count too:** a `git checkout`, a save in another program, or
  a changed `plume.toml`, `.gitignore`, user config or signature file checks the
  open documents again, with nothing to restart. In an editor that doesn't watch
  files, this shows [two seconds after your next
  edit](#when-the-server-reads-files-from-disk).
- **An open document is checked like a file named on the command line:**
  even when [`exclude`](configuration.md#exclude) covers it or its
  extension isn't one of the [`extensions`](configuration.md#extensions).
- **The open documents are checked together,** so opening a file can change what
  another one sees: with `vendor/` excluded, a `package require` of a package
  under it is `package-not-found` until you open that package's `pkgIndex.tcl`.
  Opening a file of another project (a directory with its own `plume.toml`) adds
  that project in the same way.
- **A document that isn't a file** (a new, untitled buffer) is checked on
  its own, with the settings of the workspace folder.

### Formatting

Formatting a document gives what [`plume format`](formatter.md) prints for it.
Only the lines that change are replaced, so the cursor, folds and marks elsewhere
stay.

Formatting a selection lays out the smallest run of whole commands and comments
that covers the selected lines. The run grows until it shares no line with
anything else, so selecting a part of `a; b`, of a continued command or of a
one-line body formats all of it. Other lines stay as they are, line endings
included.

- A document with a syntax error isn't formatted. The `syntax-error` is already
  a diagnostic, so there is no message.
- The line length is the only setting, and it comes from `plume.toml`: the
  editor's tab size and the like have no effect.

### Quick fixes

On a finding, the editor offers up to two actions:

- **The fix,** for a finding that [has one](rules.md#the-list).
- **`Add "# noqa: <rule>"`,** which adds the comment to the line, or the rule to a
  `noqa` that is there. It is offered only where plume has shown that the comment
  works: that finding goes, and nothing else changes. So there is none
  - for a `syntax-error`, or in a document that has one;
  - on a one-line `switch` arm, a continuation inside brackets, or in braced data;
  - on a line that holds several commands separated by `;` (`plume format` splits
    them), or a second finding of the rule;
  - where the comment would make the line too long for `line-length`, if that is
    on.

  At most ten findings of one request are tried.

**Fix all safe fixes** (`source.fixAll`, `source.fixAll.plume`) makes the document
into what [`plume check --fix`](linter.md) would write. It isn't in the list at
the cursor, since the editor has to ask for it, on save for example. By default it
doesn't trim lines, as [`trailing-whitespace`](rules.md#trailing-whitespace) is
only in `strict`; formatting does.

### Hover

- **A proc** (its name or a call) shows `proc ::ns::name {params}` and the comment
  block directly above the definition, also from another file or a package. Where
  several definitions may run, each distinct one is shown.
- **A variable** shows what it is (`parameter x of proc p, default 1`, `global
  variable x`, `x, linked by global to ::x`, ...) and the lines where it is set,
  at most 5.
- **A class** shows its `superclass` and `mixin`, its constructor, each `method`
  and `forward`, and the comment block above its definition.
- **A method** shows `oo::define ::C method m {params}` and its comment block, for
  each definition the call may run (the class's and a subclass's override).
- **A bundled command or subcommand** shows its synopsis and summary, and so does
  one of your [signature files](signatures.md).
- **The path of a `source`** shows the file it reads, and **the name of a
  `package require`** each version found and its index file.

Anything else shows nothing: an unknown command, a computed name (`$cmd`, `$$n`),
an argument, a comment, a variable in the script of `uplevel 1`, a file or package
that can't be found.

### Go to definition

- **On a call** it goes to every definition the call may run: in the file, in a
  file it [sees](workspace.md#what-each-file-sees), or in a package. It follows
  Tcl's lookup, `namespace path` and `namespace import` included: inside
  `namespace eval ns`, `helper` is `::ns::helper`, else `::helper`.
- **When no file it sees defines the name,** it gives the procs of that name in
  the whole workspace, since a procs file that the tool loads
  (`innovus -init procs.tcl`) is connected by no `source`. A call of a bundled
  command never goes there.
- **On a variable** it goes to where it is declared or first set: the parameter,
  the `variable` or `global` word that links it, every `set` of a global or
  namespace variable, and every `variable` declaration of a class variable.
- **On a class** it goes to each `oo::class create` of it.
- **On a method** it goes to the definition that the call runs (mixins first, then
  the class, then its superclasses), and to the override of each subclass.
- **On the path of a `source`** it opens the file, and **on the name of a
  `package require`** the files of the package.

A bundled command, an unknown one or a computed name leads nowhere.

### Symbols

**The outline** of a document lists its `namespace eval` bodies, procs and classes
that have a literal name, nested as written, and the methods, constructor and
destructor of each class.

**The workspace search** lists the procs, classes and methods of the workspace's
own files whose name contains the query's characters in order, ignoring case, at
most 1000. Constructors, and the symbols of packages outside the workspace, are
left out (go to definition reaches those). The first search with no document open
reads the workspace folders, which can take seconds for thousands of files. Without a
folder it finds nothing until a document under a `plume.toml` is open.

### References and highlight

**References** of a proc, a variable, a class or a method are every use of it in
the workspace's own files: the definition, each call, each read and write, and the
words that link it (`global`, `variable`, `upvar`, `namespace export` and
`import`). A proc is one name through every definition that may run for it (the
variants of an `if`, the same proc in two files). A word in a comment is no use. A
name that is in every file of a large workspace takes a second or two.

**Highlight** marks the uses in the document itself, and tells reads from writes.

A bundled command, the path of a `source` and a package have neither.

### Call hierarchy

**Incoming calls** of a proc or a method are the procs, methods and files of the
workspace that call it. A file stands for the calls at its top level. **Outgoing
calls** are the procs and methods that its body calls, without bundled commands and
without what a nested `proc` calls. A proc that an `if` defines twice gives two
items.

### Rename

Renames a proc, a method, a local, a parameter, or a global or namespace variable,
in every file of the workspace. The files are read again first.

A rename that plume can't prove complete is refused and changes nothing, and the
message gives the reason:

- **A kind it doesn't rename:** a class, a class variable, a `my variable` link, a
  bundled command, a method `oo::objdefine` gives one object, and the methods every
  object has (`destroy`, `unknown`, ...).
- **A new name Tcl can't read as the name.** A variable is ASCII letters, digits
  and `_`; a proc is letters, digits, `_`, `-` and `.`, and doesn't start with `-`;
  a parameter is never renamed to or from `args`; and a method keeps the case of its
  first letter, which says whether it is exported.
- **A new name that is taken:** by a bundled command, a proc or class of that
  namespace, a command a file calls by that name (it may be the tool's), or a
  variable of the same scope.
- **A definition outside the workspace,** in a package. Those files aren't edited.
- **A variable nothing sets:** the tool that runs the script may set it.
- **A use it can't tell:** the name as a whole word where it isn't the word of a
  command that names it (`lsort -command f`, `rename f g`, `puts "f $x"`), or as a
  bare word of a command plume can't see into. The message lists up to five places.
  A computed call (`$cmd`, `eval $s`) doesn't count by itself.
- **A local whose proc may use variables by names plume can't see** (`eval $s` in
  its body, a callee that `upvar`s into it).
- **A `namespace export` or `import` pattern** that matches the old name and not
  the new one.

**A method** is renamed with every definition of the name in its class hierarchy,
its calls through `my`, `[self]` and objects whose class plume knows, and its name
in `export`, `unexport`, `filter`, `renamemethod`, `deletemethod` and
`forward ... my m`. It is refused when
- some word may be a call of it that plume can't prove (`$o m` of an object of
  unknown class, `[list $o m]`, `set cmd {my m}`);
- part of the hierarchy can't be read, or has an `unknown` method while some file
  uses the new name;
- one object has a method of that name of its own, or a global that holds such an
  object is set in more than one place.

A name built at run time (`my $prefix$x`) isn't seen.

Renaming a local that `global` or `variable` links renames the global. One that
`upvar` links renames the alias only, and the other word of `upvar #0` is the
global's.

### Completion

The list starts with what you typed (case matters), and each item shows its
synopsis or parameters and its comment or summary.

- **A command:** the procs of the document and of the files it sees, under the
  shortest name that runs them from there; then the bundled commands, those of your
  [signature files](signatures.md), the TclOO classes and the named objects; and
  last the procs of the workspace's other files. In the definition script of a
  class, `method`, `superclass` and the like come first.
- **After a command:** its subcommands; after a `-`, the options the call can still
  take; and the clause words of `if` and `try`.
- **A variable,** after `$` and where a command takes a name (`set`, `incr`,
  `info exists`, ...): in a body, its parameters, every name it sets or links, and
  the class's variables; elsewhere, the global and namespace variables that the
  document and the files it sees set, Tcl's own, and the
  [`known-globals`](configuration.md#project-known-globals). After `$::`, the
  qualified names.
- **A package,** after `package require`: those plume has read an index of, Tcl's
  own, and the common ones it knows by name.
- **A file,** after `source`: the workspace's own `.tcl` and `.tm` files, one path
  segment at a time, beside the document first and then from the workspace root;
  the same in `[file join [file dirname [info script]] ...]`.
- **A method:** after `my`, every method of the class; after `[self]`, `$o` whose
  class plume knows, or an object made by `C create obj`, the exported ones; after a
  class name, `create`, `new` and `destroy`; after `self`, its subcommands.

There is nothing in a comment, a braced word of data, a quoted word outside its
substitutions, or a script that runs somewhere plume can't see
(`uplevel 1 {...}`: no variables).

### Signature help

While you type a call, it shows what the call takes and marks the parameter the
cursor is on:

- a bundled command, or one of your own [signature files](signatures.md): the line
  of its synopsis that fits the words typed, with its summary;
- a proc, a method or a constructor: its parameters as `wrong # args` prints them
  (`p a ?b? ?arg ...?`), with its comment.

No parameter is marked when the synopsis names none for the word, as for the words
of a repeated `key value` pair in some commands.

### Semantic tokens

The editor colours each name by what plume resolves it to, which a grammar can't
tell in Tcl: a `#` that starts no comment, a call of a proc of another file, a
braced word that is a script. Strings, numbers, operators, braced data and names
plume doesn't resolve are left to the editor's grammar.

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
variable) and `defaultLibrary`.

## The workspace folders

The server behaves like `plume check` run in the workspace folder that the editor
sends, wherever the server process was started:

- a file under a `plume.toml` has that config's directory as its
  [workspace root](workspace.md#the-workspace-root), as in the CLI;
- a file with no `plume.toml` above it has as its root the innermost workspace
  folder that holds it, or else the first folder, and takes its settings from the
  user config.

With several folders, their open documents are checked together, and hover,
references, rename and the workspace search span them. You can add and remove
folders while the server runs.

**With no folder** (a single file opened on its own), a file with no `plume.toml`
above it is checked alone, and the cross-file checks stay quiet: plume doesn't walk
your home directory because an editor opened one file in it. A file under a
`plume.toml` still gets its project.

A relative `TCLLIBPATH` entry, and a [`tclsh`](configuration.md#project-tclsh)
setting with a `/` in it, are read against the first folder. The `tclsh` that plume
asks for the installed packages is looked up on the server's own `PATH`, where a `.`
or an empty entry means the directory the server was started in: opening a folder
never runs a `tclsh` that lies in it.

## Config errors

A broken `plume.toml` or signature file isn't a finding. The editor shows the
message that `plume check` prints after `plume: error: `, once until the config is
repaired, and the files that config governs get no diagnostics, formatting or
symbols. A broken user config governs every file. The warning about an ignored
[`tclsh`](configuration.md#project-tclsh) is shown the same way and stops nothing.

## When the server reads files from disk

**After an edit** the server checks only the documents you changed and those that
see them, so an edit costs little however large the project is.

**A full check** reads every file of the project: about 0.3 s for 700 files, and
0.7 s for 3,000 files and 75 MB. It happens at the start, when a config or signature
file or the workspace folders change, and when a file appears or goes that the last
one didn't know, or an open document needs other signature files, package paths or
projects. Most requests that arrive during it wait, and a rename does one first.
With [`cache = true`](configuration.md#cache) in the project's config, the server
takes from disk what an earlier one, or a `plume check`, learned about the files, and
starts sooner in a project with many packages.

**An editor that watches files** tells the server what changed on disk. A change to
a file that is open is ignored, since the editor's text counts, and so is one to a
file that [`exclude`](configuration.md#exclude) or
[`.gitignore`](configuration.md#respect-gitignore) covers and that no check read. An
ignored `pkgIndex.tcl` or `.tm` still counts.

**The idle read** finds the changes that nothing reported. Two seconds after a check,
when nothing has changed since, the server reads the project again in steps of about
10 ms, so typing doesn't wait for it, and checks again if something differs. An edit
stops it, and it starts over after that edit's check. A change made during the check
that an idle read asked for shows after your next edit.

## Protocol details

For those who set up or write a client:

- **Text:** the server asks for the whole document on every change
  (`textDocumentSync` full), and positions are in UTF-16 code units. A lone
  surrogate is read as U+FFFD, and a URI with a raw space, `[` or non-ASCII
  character is answered under its percent-encoded form.
- **Exit code:** `0` after `shutdown` and `exit`, and `1` when the input ends without
  them, or after a header it can't read. A message that isn't JSON-RPC or UTF-8 is
  skipped, with the reason on stderr.
- **Diagnostics** have the rule name as `code` and `plume` as `source`.
- **`null`** is the answer for a document that isn't open, and for formatting and
  document symbols under a broken config (with a `window/showMessage`). Formatting
  gives `null` for a syntax error, and `[]` when nothing changes.
- **Code actions** are computed from the server's own findings in the current text,
  whatever diagnostics the client sends. Fixes are marked preferred, `noqa` actions
  aren't, and `source.fixAll` comes only when `only` asks for it.
- **Edits** are `documentChanges` with the document's version for a client that takes
  those, so that it refuses an edit of other text, and else `changes`. In a rename, a
  file that isn't open has the version `null`. A refused rename is the error
  `RequestFailed`.
- **Hover** is markdown, whatever `contentFormat` says.
- **Document symbols** are `DocumentSymbol`s for a client with
  `hierarchicalDocumentSymbolSupport`, else `SymbolInformation`s, depth first, with
  the parent's name as `containerName`. `oo::define C self` definitions are no symbol
  of `C`.
- **References** have the name part as their range (`x` of `foo::x` and `$x`), and
  come in path order, then source order, as workspace symbols do.
- **Call hierarchy** items carry no data: one whose text has changed since gives `[]`.
- **Completion** is asked for at `$`, `:` and `-`, and signature help at a space. At
  most 1000 items come, with `isIncomplete` when the list was cut.
- **Waiting:** completion, signature help and semantic tokens read the text as it is
  now and the other files as the last check saw them, without waiting for the check
  that an edit owes. A document that no check has seen runs it first, except for
  semantic tokens in a client with `workspace/semanticTokens/refresh`, which is told
  to ask again. Tokens come for `full` and `range`, with no delta.

## Limits

**What it can't see:**

- **Definitions are best effort.** Code plume can't read (a computed `namespace
  path`, a command made by `interp alias`, a `rename`) can still make another
  command run. An untitled document, or one outside any workspace, navigates only
  within itself.
- **A method call needs an object whose class plume knows:** `$o m` where `$o` comes
  from anywhere but `C new` or `C create` has no hover, definition, references or
  completion. Where an `oo::objdefine` may have changed `$o`, it has no hover or
  definition.
- **The caller's variable of `upvar 1`** leads nowhere, and isn't offered by
  completion.
- **A variable at namespace level is a best guess.** In `namespace eval ns { set y 2 }`
  Tcl writes `::ns::y`, or `::y` when that already exists. plume takes `::y` when the
  same file sets it at its top level before, unconditionally, and nothing has declared
  `::ns::y`. When only another file sets `::y`, a rename of either name is refused.
- **A braced argument of a command plume can't see into** (`foreach_in_collection c $l
  {puts $x}`) is read as a script in the scope of the call. A `global` in it links the
  names of the proc it is in, for navigation only.
- **Completion** sees a `source` or `package require` you just typed only for files the
  workspace already holds: a package outside it brings its commands after the next
  check. It has no snippets, and nothing after `next`. A file name that would need
  quoting is left out.

**Rename:**

- **Files outside the workspace still use the old name,** as does a tool that reads a
  renamed global or calls a renamed proc.
- **A string that holds a local's name** doesn't stop its rename.
- **A script that runs later, at the global level,** may use a local's name for a
  global. The rename is refused when the script belongs to `bind` or follows an option
  that ends in `command` (`button -command`); in any other command plume doesn't know,
  the local is renamed in it too. A [signature file](signatures.md) with
  `context = "global"` settles it.

**Changes on disk:**

- **An editor without file watchers shows a change on disk two seconds after your next
  edit,** or when you rename something. Neovim on Linux is one: its client doesn't let
  a server register watchers there.
- **Some changes are missed by editors that do watch,** and show in the same way: a
  deleted folder; a changed user config or signature file, where the editor takes only
  plain globs; and a file created in a directory that
  [`exclude`](configuration.md#exclude) covers.

**The server itself:**

- **It is one thread:** a format or code action request waits for the check that is
  running, and a code action or a hover for the one that is owed too.
- **It keeps the text of every file it read,** so its memory grows with the project: at
  its peak 1.8 GB on a tree of 74 MB that holds a 27 MB file. `exclude` what you don't
  need checked.
- **Paths are Unix-style.** A document whose URI isn't a `file` URI on this machine is
  checked as a document that isn't a file.
