# The formatter

```sh
plume format [PATHS...] [--check] [--diff] [--config FILE] [--signatures FILE]...
             [--jobs N] [--force-exclude]
plume format - [--stdin-filename PATH]
```

PATHS are files or directories (default `.`). Directories are searched
recursively for `.tcl`, `.tm`, `.sdc` and `.upf` files (the config's
`extensions`), skipping hidden files and directories and the config's
`exclude` patterns. Both commands walk directories this way. A file that is
named is always read, unless `--force-exclude` is given: see
[named paths](configuration.md#named-paths).

A link to a file is formatted only if you name it, and then the file it leads to
is: a link found in a directory may lead out of the project.

A file is replaced by a whole new one, with its mode and owner, so a full disk or a
quota never leaves half of it. Where that can't be done (the file has hard links, or
its directory isn't writable) it is written over, and gets its old text back if that
fails.

| Mode | Writes files | Output | Exit code |
| --- | --- | --- | --- |
| `plume format PATHS` | yes, in place | summary on stderr | `0` |
| `--check` | no | `would reformat PATH` for each file that would change | `1` if any would change, else `0` |
| `--diff` | no | a unified diff of each change | `0` |
| `--check --diff` | no | both | `1` if any would change, else `0` |
| `-` (stdin) | no | the formatted text on stdout | `0` |
| `- --check` | no | nothing | `1` if it would change, else `0` |
| `- --diff` | no | the diff | `0` |

Files are formatted on every core; `--jobs N` uses N threads.

`--stdin-filename PATH` sets the name used for stdin in messages and diffs.

Exit code `2` means an error, and wins over `1`. A file is **refused**, left
untouched, if it has a syntax error or isn't valid UTF-8; the other files are
still formatted:

```bash
plume: error: flow/bad.tcl:7:12: missing close-brace; not formatted
3 files reformatted, 5 files left unchanged, 1 file failed.
```

An error inside a braced expression doesn't refuse the file. That expression
is left as written.

## Style

The only setting is the line length ([`line-length`](configuration.md#line-length),
100 by default). plume:

- indents bodies by 4 spaces, never tabs, including `namespace eval` bodies;
- puts exactly one space between words;
- indents a backslash-continued line one level past its command;
- removes trailing whitespace, and needless `;`;
- splits `a; b` onto two lines, and writes a trailing comment as `cmd ;# note`;
- keeps at most 2 blank lines at top level and 1 inside a body;
- spaces braced expressions: `{$a + $b * 2}`, `max($x, 1)`;
- breaks a line longer than the line length (see [below](#long-lines));
- keeps your line breaks: it never joins lines, and splits short ones only
  where this list says so. There are three exceptions: an empty command
  substitution `[⏎]` becomes `[]`, a one-line body holding several
  `;`-separated commands is split one command per line, and a continuation `\`
  left with nothing to continue (before a `;` that ends the command, or at the
  end of the file) is dropped;
- keeps one space or one line break in a body that holds nothing else: to Tcl,
  `destructor {}` deletes the destructor, and `destructor { }` is one that does
  nothing;
- writes every line ending in the style of the file's first one: CRLF if
  that is `\r\n`, LF otherwise, so a file with mixed line endings comes out
  with one style;
- ends the file with a line ending;
- keeps a UTF-8 BOM;
- leaves what follows a Ctrl-Z (`\x1a`) as it is: Tcl stops reading a file there,
  and some scripts read the rest as data.

It never changes a string value. Braced data, quoted strings, and the braced
arguments of commands it doesn't know are copied byte for byte:

```tcl
proc  p {a b} {
  set  x [expr {$a+$b*2}];  set y {  keep   this  }
  if {$x>1} { puts "big  x" }
foreach_in_collection c $cs {
puts $c
}
}
```

becomes

```tcl
proc p {a b} {
    set x [expr {$a + $b * 2}]
    set y {  keep   this  }
    if {$x > 1} {puts "big  x"}
    foreach_in_collection c $cs {
puts $c
}
}
```

The `foreach_in_collection` body is untouched because plume doesn't know that
command takes a script. A [signature file](signatures.md) tells it.

### Long lines

A command with two or more options gets one option to a line, other commands
are filled, one-line bodies are opened, and an expression is broken before
its `&&` and `||`, or else before the operator that crosses the limit or
between the arguments of a function (`max($a, $b)`):

```tcl
create_clock \
    -name core_clk \
    -period 2.5 \
    -waveform {0 1.25} [get_ports clk]
set cells [concat $macro_cells $register_cells $clock_gating_cells $level_shifters \
    $isolation_cells]
if {[llength $macro_cells] > $macro_limit
    && [llength $register_cells] > $register_limit} {
    puts "too many cells"
}
```

A word that fits on no line, such as a long string, gets one of its own if that
makes the line it was on at least four columns shorter: after `return -code error`,
but not after `puts`.

A line stays long where a break would change a value or not help: comments,
the inside of strings and braced data, and a script given to `after`. Lines
with a URL or a `noqa` comment are left alone too, and a comment at the end of
a line doesn't count.

### Keeping a layout

To keep a table or a hand-aligned block as you wrote it, put it between two
comments, each on a line of its own:

```tcl
# plume-format off
set corner(slow)  {ss  0.72  125}
set corner(typ)   {tt  0.80   25}
# plume-format on
```

Without an `on` in the same script, everything to the end of that script (the
body, or the file) is kept. A syntax error in a kept block still refuses the
file, and its line endings still follow the first one's style.

`after cancel` can find a script by its text. In a file that calls
`after cancel {script}`, the scripts given to `after` are kept as written too, and
in one that calls `after cancel $x`, those whose text is also a value there
(`set x {script}`), or an element of a list in one. plume formats one file at a time, so it can't do that for a
script that `after` gets in one file and `after cancel` in another: cancel by the
id that `after` returns, or put `# plume-format off` above the `after`.
