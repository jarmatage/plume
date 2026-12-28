# Corpus

Working open-source Tcl that plume is checked against. None of it is kept in
this repository; each tree is pinned by its content:

| Name | What is checked | Source |
| --- | --- | --- |
| `tcllib` | `modules/` of [tcllib](https://core.tcl-lang.org/tcllib/) 2.0 | `https://core.tcl-lang.org/tcllib/uv/tcllib-2.0.tar.gz`, sha256 `590263de0832ac801255501d003441a85fb180b8ba96265d50c4a9f92fde2534` |
| `orfs` | the scripts, platforms and designs under `flow/` of [OpenROAD-flow-scripts](https://github.com/The-OpenROAD-Project/OpenROAD-flow-scripts) | commit `4d6cab2e7afe6b3eeb96b0dc625e405772aa4a92` |
| `openlane` | every `.tcl`, `.sdc` and `.tm` file of [OpenLane](https://github.com/The-OpenROAD-Project/OpenLane) | commit `86f34b3484a1709e9058c6bfa4b1bc49aeae8335` |
| `tcltest` | `tests/` of the [Tcl](https://www.tcl-lang.org/) 8.6.17 source | `https://prdownloads.sourceforge.net/tcl/tcl8.6.17-src.tar.gz`, sha256 `a3903371efcce8a405c5c245d029e9f6850258a60fa3761c4d58995610949b31` |

The licenses are in the trees: BSD-style for tcllib, Tcl and
OpenROAD-flow-scripts, Apache 2.0 for OpenLane.

## Running it

    just corpus

builds the release binary, downloads what isn't in `target/corpus/` yet, and
checks each tree `NAME` with the settings of `NAME.toml`. It exits 0 when the
findings are those of `NAME.expected` in every tree, and otherwise prints the
differences and exits 1. What it got is in `target/corpus/NAME.actual`. It
needs the network the first time. `just check` runs it when plume's code or a
file of this directory has changed.

`sh scripts/corpus.sh NAME...` checks only those trees, with the release
binary that is already built.

## Recording a finding

A finding is false when what it says isn't so for that code: fix plume. A
true finding goes into `NAME.expected`, the line as `plume check --format
concise` prints it, under a `#` comment that says why it is true:

- a bug in the tree, shown with `tclsh` 8.6 where a script can show it;
- a package the corpus run can't find;
- a deliberate use of what the rule exists to flag (`set $variable $value`
  for `dollar-in-name`).

The order of the lines doesn't matter.

## Measuring what plume catches

The findings above show that plume stays quiet on working code. How many
mistakes it finds is measured by

    just typos

which takes one to four minutes after the build (`--count 100` less). It puts one slip of the keyboard
at a time (a letter dropped, doubled, replaced, or swapped with the next) into
the flow scripts of `orfs` and `openlane`, 400 of each kind, and counts those
that give a finding the file didn't have. The slips depend only on the scripts
and `--seed`, so two builds are compared on the same ones; `--json FILE` writes
each slip and what plume said of it. No check runs it: run it by hand before
and after a change to a "did you mean" finding, or to what makes plume quiet.

With the default seed, at 0.1.0 and since:

| Seeded typo | Slips | `standard`, 0.1.0 | now | `strict`, 0.1.0 | now |
| --- | --- | --- | --- | --- | --- |
| variable in a proc | 400 | 63.2% | 91.0% | 64.8% | 91.8% |
| variable at top level | 400 | 34.0% | 88.5% | 39.2% | 89.2% |
| built-in command | 400 | 26.8% | 79.2% | 63.5% | 92.8% |
| call of a project proc | 400 | 1.2% | 44.2% | 65.2% | 81.0% |
| dropped ] } or " | 400 | 97.2% | 97.2% | 97.8% | 97.8% |

Most of the missed calls of a proc have the slip in a short word (`log_cmd`) or in one
that makes another word. A few mean a proc of a `namespace eval` in a file that plume
can't connect to the call.

Another seed moves a figure by about three points. Some slips can't be told
from a real name, so none of these can reach 100%: many of the missed built-in
commands are short (`pts`), or end in another letter (`putsx`), as a helper's
name may.

## Running formatted code

    just formatted-suite

formats a copy of tcllib and runs its tests on it and on the original, which takes
about four minutes (`just formatted-suite math` tests one module). It exits 1 if a
test file gives other results on the formatted sources. This is the only check that
runs what `plume format` writes, so run it before a release and after a change to the
formatter.

## Comparing two builds

A change that should find the same as before is compared on whole trees, in
`standard` and `strict`:

    python3 scripts/compare.py BASE HEAD TREE [PATH...]

`BASE` and `HEAD` are two release binaries (keep a copy of the first, since a
build overwrites it), and `TREE` is a directory such as `target/corpus/tcllib`
or one that `scripts/large-tree.sh` writes. It prints the findings that only one
of them has and exits 1 if there are any. `--config corpus/NAME.toml` checks
with the settings of the corpus, and `--time N` measures CPU time, wall time and
peak memory instead, beside those of `BASE` against itself.
