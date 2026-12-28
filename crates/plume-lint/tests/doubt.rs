//! Why a rule stays quiet: each reason that [`explain_in`] may give, in a
//! script with its cause, next to the same script without it, which gives the
//! finding.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::{REGISTRY, TCL_SOURCE, options_with, position, token_soup};
use plume_analysis::testing::MemoryHost;
use plume_analysis::{FileContext, Workspace, WorkspaceOptions};
use plume_lint::{DOUBTS, Explained, LintOptions, Mode, Quiet, RuleSet, explain_in, lint, lint_in};
use proptest::prelude::*;

/// The files of a workspace; the first is the one that is checked.
type Files = &'static [(&'static str, &'static str)];

/// A reason and a place where it holds.
struct Row {
    doubt: &'static str,
    rule: &'static str,
    /// The files with the cause.
    unsure: Files,
    /// The place where the rule is quiet, what it would say, and the reason in
    /// parentheses.
    quiet: &'static str,
    /// The files without the cause.
    sure: Files,
}

const fn row(
    doubt: &'static str,
    rule: &'static str,
    unsure: Files,
    quiet: &'static str,
    sure: Files,
) -> Row {
    Row {
        doubt,
        rule,
        unsure,
        quiet,
        sure,
    }
}

/// A script that calls what `b.tcl` defines.
const SOURCED: &str = concat!(
    "source [file join [file dirname [info script]] b.tcl]\n",
    "f 1\n"
);

const SOURCE_B: &str = "source [file join [file dirname [info script]] b.tcl]\n";

const COMMANDS: &[Row] = &[
    row(
        "replaced",
        "command-args",
        &[(
            "/w/a.tcl",
            "rename puts _puts\ninterp alias {} puts {} log\nputs a b c d\n",
        )],
        "3:10 wrong # args: should be \"puts ?-nonewline? ?channelId? string\" (line 1 may give the name \"puts\" to another command)",
        &[("/w/a.tcl", "puts a b c d\n")],
    ),
    row(
        "replaced",
        "abbreviated-name",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "string len x\n"
                ),
            ),
            ("/w/b.tcl", "proc string {args} {}\n"),
        ],
        "2:8 \"len\" is an abbreviation of \"length\" (a proc of another file may replace \"string\")",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "string len x\n"
                ),
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "replaced",
        "command-args",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "puts a b c d\n"
                ),
            ),
            (
                "/w/b.tcl",
                "rename puts _puts\ninterp alias {} puts {} log\n",
            ),
        ],
        "2:10 wrong # args: should be \"puts ?-nonewline? ?channelId? string\" (another file may give the name \"puts\" to another command)",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "puts a b c d\n"
                ),
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "reconfigured",
        "command-args",
        &[(
            "/w/a.tcl",
            "namespace ensemble configure string -map $map\nstring shout x\n",
        )],
        "2:8 unknown subcommand \"shout\": must be bytelength, cat, compare, equal, first, index, is, last, length, map, match, range, repeat, replace, reverse, tolower, totitle, toupper, trim, trimleft, trimright, wordend, or wordstart (a script may give \"string\" other subcommands)",
        &[("/w/a.tcl", "string shout x\n")],
    ),
    row(
        "data",
        "command-args",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "if 1 {\n    incr n abc\n}\n"
                ),
            ),
            ("/w/b.tcl", "proc if {args} {}\n"),
        ],
        "3:12 expected integer but got \"abc\" (it is in an argument of \"if\" on line 2, which may not run it)",
        &[("/w/a.tcl", "if 1 {\n    incr n abc\n}\n")],
    ),
    row(
        "caught",
        "expr-syntax",
        &[("/w/a.tcl", "catch {\n    expr {$a + nn}\n}\n")],
        "2:16 invalid bareword \"nn\"; a string needs quotes, and a variable a \"$\" (\"catch\" on line 1 catches the error)",
        &[("/w/a.tcl", "expr {$a + nn}\n")],
    ),
    row(
        "function-defined",
        "command-args",
        &[(
            "/w/a.tcl",
            "proc tcl::mathfunc::sin {a b} {}\nexpr {sin(1, 2)}\n",
        )],
        "2:7 too many arguments for math function \"sin\" (a script may define the function)",
        &[("/w/a.tcl", "expr {sin(1, 2)}\n")],
    ),
];

const NAMES: &[Row] = &[
    row(
        "unknown-handler",
        "unknown-command",
        &[("/w/a.tcl", "frob x\nproc $n {} {}\n")],
        "1:1 unknown command \"frob\" (line 2 may make any command valid)",
        &[("/w/a.tcl", "frob x\n")],
    ),
    row(
        "unknown-handler",
        "unknown-command",
        &[("/w/a.tcl", "proc unknown {args} {}\nif 1 {\n}\nelse {\n}\n")],
        "4:1 unknown command \"else\"; it must be on the line of the \"}\" that ends the \"if\" body (line 1 may make any command valid)",
        &[("/w/a.tcl", "if 1 {\n}\nelse {\n}\n")],
    ),
    row(
        "unknown-handler",
        "unknown-command",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "frob x\n"
                ),
            ),
            ("/w/b.tcl", "proc unknown {args} {}\n"),
        ],
        "2:1 unknown command \"frob\" (another file may make any command valid)",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "frob x\n"
                ),
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "commands-unknowable",
        "unknown-command",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "frob x\n"
                ),
            ),
            ("/w/b.tcl", "load lib.so\n"),
        ],
        "2:1 unknown command \"frob\" (another file loads code that plume can't read, which may define it)",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "frob x\n"
                ),
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "after-stop",
        "unknown-command",
        &[("/w/a.tcl", "source $file\nfrob x\n")],
        "2:1 unknown command \"frob\" (line 1 sources a file that plume can't follow)",
        &[("/w/a.tcl", "frob x\nsource $file\n")],
    ),
    row(
        "after-stop",
        "unknown-command",
        &[("/w/a.tcl", "load lib.so\nfrob x\n")],
        "2:1 unknown command \"frob\" (line 1 loads a binary library)",
        &[("/w/a.tcl", "frob x\n")],
    ),
    row(
        "after-stop",
        "unknown-command",
        &[("/w/a.tcl", "package require nosuch\nfrob x\n")],
        "2:1 unknown command \"frob\" (line 1 requires the package \"nosuch\", which plume can't read)",
        &[("/w/a.tcl", "package require msgcat\nfrob x\n")],
    ),
    row(
        "after-stop",
        "unknown-command",
        &[("/w/a.tcl", "package require $p\nexpr {frob(1)}\n")],
        "2:7 unknown math function \"frob\" (line 1 requires a package that plume can't name)",
        &[("/w/a.tcl", "expr {frob(1)}\n")],
    ),
    row(
        "after-stop",
        "unknown-command",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    frob x\n}\nnamespace import $names\n",
        )],
        "2:5 unknown command \"frob\" (line 4 imports commands that plume can't see, and the body around this may run after it)",
        &[("/w/a.tcl", "proc p {} {\n    frob x\n}\n")],
    ),
    row(
        "after-stop",
        "unknown-command",
        &[("/w/a.tcl", "interp alias {} a {} $b\nfrob x\n")],
        "2:1 unknown command \"frob\" (line 1 gives a name to a command that plume can't see)",
        &[("/w/a.tcl", "interp alias {} a {} b\nfrob x\n")],
    ),
    row(
        "after-stop",
        "unknown-command",
        &[("/w/a.tcl", "auto_load x\nfrob x\n")],
        "2:1 unknown command \"frob\" (line 1 loads commands that plume can't see)",
        &[("/w/a.tcl", "frob x\n")],
    ),
    row(
        "data",
        "unknown-command",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "if 1 {\n    frob x\n}\n"
                ),
            ),
            ("/w/b.tcl", "proc if {args} {}\n"),
        ],
        "3:5 unknown command \"frob\" (it is in an argument of \"if\" on line 2, which may not run it)",
        &[("/w/a.tcl", "if 1 {\n    frob x\n}\n")],
    ),
    row(
        "replaced",
        "unknown-command",
        &[(
            "/w/a.tcl",
            "rename expr _expr\ninterp alias {} expr {} log\nexpr {frob(1)}\n",
        )],
        "3:7 unknown math function \"frob\" (line 1 may give the name \"expr\" to another command)",
        &[("/w/a.tcl", "expr {frob(1)}\n")],
    ),
    row(
        "caught",
        "unknown-command",
        &[("/w/a.tcl", "source $file\ncatch {\n    foreahc a b c\n}\n")],
        "3:5 unknown command \"foreahc\"; did you mean \"foreach\"? (\"catch\" on line 2 catches the error)",
        &[("/w/a.tcl", "source $file\nforeahc a b c\n")],
    ),
    row(
        "caught",
        "misspelled-proc",
        &[(
            "/w/a.tcl",
            "proc read_design {} {}\ncatch {\n    read_desgin\n}\n",
        )],
        "3:5 unknown command \"read_desgin\"; did you mean \"read_design\"? (\"catch\" on line 2 catches the error)",
        &[("/w/a.tcl", "proc read_design {} {}\nread_desgin\n")],
    ),
];

const CALLS: &[Row] = &[
    row(
        "other-definition",
        "command-args",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "proc f {a} {}\nf 1 2\n"
                ),
            ),
            ("/w/b.tcl", "proc f {a b} {}\n"),
        ],
        "3:1 wrong # args: should be \"f a\" (another file defines the proc too)",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "proc f {a} {}\nf 1 2\n"
                ),
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "other-interpreter",
        "command-args",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "interp eval $i {\n    f 1 2\n}\n"
                ),
            ),
            ("/w/b.tcl", "proc f {a} {}\n"),
        ],
        "3:5 wrong # args: should be \"f a\" (line 2 runs it in another interpreter)",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "interp eval {} {\n    f 1 2\n}\n"
                ),
            ),
            ("/w/b.tcl", "proc f {a} {}\n"),
        ],
    ),
    row(
        "data",
        "command-args",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "if 1 {\n    f 1 2\n}\n"
                ),
            ),
            ("/w/b.tcl", "proc if {args} {}\nproc f {a} {}\n"),
        ],
        "3:5 wrong # args: should be \"f a\" (it is in an argument of \"if\" on line 2, which may not run it)",
        &[
            (
                "/w/a.tcl",
                concat!(
                    "source [file join [file dirname [info script]] b.tcl]\n",
                    "if 1 {\n    f 1 2\n}\n"
                ),
            ),
            ("/w/b.tcl", "proc f {a} {}\n"),
        ],
    ),
    row(
        "expanded-words",
        "unknown-method",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nset o [C new]\n$o zap {*}$l\n",
        )],
        "3:4 unknown method \"zap\" for class \"C\" (a \"{*}\" gives the call words that plume can't see)",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nset o [C new]\n$o zap $l\n",
        )],
    ),
    row(
        "class-incomplete",
        "unknown-method",
        &[(
            "/w/a.tcl",
            "oo::class create C {superclass $p}\nproc p {} {\n    set o [C new]\n    $o zap\n}\n",
        )],
        "4:8 unknown method \"zap\" for class \"C\" (plume doesn't see the whole class)",
        &[(
            "/w/a.tcl",
            "oo::class create C {}\nproc p {} {\n    set o [C new]\n    $o zap\n}\n",
        )],
    ),
    row(
        "own-methods",
        "unknown-method",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nC create obj\noo::objdefine obj method x {} {}\nproc p {} {\n    set o [C new]\n    $o zap\n}\n",
        )],
        "6:8 unknown method \"zap\" for class \"C\" (a script gives the class or an object methods of its own)",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nC create obj\nproc p {} {\n    set o [C new]\n    $o zap\n}\n",
        )],
    ),
    row(
        "retyped",
        "unknown-method",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nproc reset {} {global o; set o 1}\nset o [C new]\n$o zap\n",
        )],
        "4:4 unknown method \"zap\" for class \"C\" (other code may set the variable to another object)",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nset o [C new]\n$o zap\n",
        )],
    ),
    row(
        "retyped",
        "unknown-method",
        &[(
            "/w/a.tcl",
            "oo::class create C {method run {s} {uplevel 1 $s}}\nset o [C new]\n$o run $s\n$o zap\n",
        )],
        "4:4 unknown method \"zap\" for class \"C\" (other code may set the variable to another object)",
        &[(
            "/w/a.tcl",
            "oo::class create C {method run {s} {list $s}}\nset o [C new]\n$o zap\n",
        )],
    ),
    row(
        "other-command",
        "command-args",
        &[(
            "/w/a.tcl",
            "oo::class create C {constructor {a} {list $a}}\nrename D C\nC new\n",
        )],
        "3:1 wrong # args: should be \"C new a\" (a proc or another command may have the name of the class or object)",
        &[(
            "/w/a.tcl",
            "oo::class create C {constructor {a} {list $a}}\nC new\n",
        )],
    ),
    row(
        "unknown-handler",
        "unknown-method",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nproc $n {} {}\nproc p {} {\n    set o [C new]\n    $o zap\n}\n",
        )],
        "5:8 unknown method \"zap\" for class \"C\" (line 2 may make any command valid)",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {}}\nproc p {} {\n    set o [C new]\n    $o zap\n}\n",
        )],
    ),
    row(
        "replaced",
        "unknown-method",
        &[(
            "/w/a.tcl",
            "oo::class create C {method m {} {my zap}}\ninterp alias {} my {} log\n",
        )],
        "1:37 unknown method \"zap\" for class \"C\" (line 2 may give the name \"my\" to another command)",
        &[("/w/a.tcl", "oo::class create C {method m {} {my zap}}\n")],
    ),
    row(
        "conditional",
        "redefined-builtin",
        &[("/w/a.tcl", "if {$x} {\n    proc puts {args} {}\n}\n")],
        "2:10 proc redefines the known command \"puts\" (it is in \"if\" on line 1, and may not run)",
        &[("/w/a.tcl", "proc puts {args} {}\n")],
    ),
    row(
        "conditional",
        "proc-redefined",
        &[(
            "/w/a.tcl",
            "proc f {a} {}\nif {$x} {\n    proc f {a b} {}\n}\n",
        )],
        "3:10 proc \"f\" is redefined with different parameters (first defined on line 1) (it is in \"if\" on line 2, and may not run)",
        &[("/w/a.tcl", "proc f {a} {}\nproc f {a b} {}\n")],
    ),
    row(
        "after-return",
        "redefined-builtin",
        &[("/w/a.tcl", "if {$x} return\nproc puts {args} {}\n")],
        "2:6 proc redefines the known command \"puts\" (the file may end at the \"return\" on line 1)",
        &[("/w/a.tcl", "proc puts {args} {}\n")],
    ),
    row(
        "conditional",
        "command-before-require",
        &[
            ("/w/a.tcl", "if {$x} {foo::run}\npackage require foo\n"),
            (
                "/w/foo/pkgIndex.tcl",
                "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n",
            ),
            ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
        ],
        "1:10 \"foo::run\" is a command of package \"foo\", which is required later (line 2) (it is in \"if\" on line 1, and may not run)",
        &[
            ("/w/a.tcl", "foo::run\npackage require foo\n"),
            (
                "/w/foo/pkgIndex.tcl",
                "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n",
            ),
            ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
        ],
    ),
    row(
        "anything-loaded",
        "command-before-require",
        &[
            ("/w/a.tcl", "eval $x; foo::run\npackage require foo\n"),
            (
                "/w/foo/pkgIndex.tcl",
                "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n",
            ),
            ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
        ],
        "1:10 \"foo::run\" is a command of package \"foo\", which is required later (line 2) (line 1 may load any package)",
        &[
            ("/w/a.tcl", "foo::run\npackage require foo\n"),
            (
                "/w/foo/pkgIndex.tcl",
                "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n",
            ),
            ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
        ],
    ),
    row(
        "anything-loaded",
        "command-before-require",
        &[
            ("/w/a.tcl", "foo::run\npackage require foo\n"),
            (
                "/w/foo/pkgIndex.tcl",
                "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n",
            ),
            ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
            (
                "/w/main.tcl",
                "eval $x\nsource [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
        "1:1 \"foo::run\" is a command of package \"foo\", which is required later (line 2) (a file that loads this one may load any package before)",
        &[
            ("/w/a.tcl", "foo::run\npackage require foo\n"),
            (
                "/w/foo/pkgIndex.tcl",
                "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n",
            ),
            ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
        ],
    ),
];

const VARIABLES: &[Row] = &[
    row(
        "unseen-variables",
        "unknown-variable",
        &[("/w/a.tcl", "proc p {} {\n    eval $c\n    puts $x\n}\n")],
        "3:10 can't read \"x\": no such variable (line 2 runs a script that plume can't read)",
        &[("/w/a.tcl", "proc p {} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[("/w/a.tcl", "proc p {} {\n    set $n 1\n    puts $x\n}\n")],
        "3:10 can't read \"x\": no such variable (line 2 names a variable that plume can't read)",
        &[("/w/a.tcl", "proc p {} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    source b.tcl\n    puts $x\n}\n",
        )],
        "3:10 can't read \"x\": no such variable (line 2 sources a file here)",
        &[("/w/a.tcl", "proc p {} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    dict with d {}\n    puts $x\n}\n",
        )],
        "3:10 can't read \"x\": no such variable (line 2 sets a variable for each key of a dictionary)",
        &[("/w/a.tcl", "proc p {} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[("/w/a.tcl", "proc p {} {\n    info locals\n    puts $x\n}\n")],
        "3:10 can't read \"x\": no such variable (line 2 asks for the names of the variables)",
        &[("/w/a.tcl", "proc p {} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    array set a $l\n    puts $x\n}\n",
        )],
        "3:10 can't read \"x\": no such variable (line 2 sets an array to a list that plume can't read)",
        &[("/w/a.tcl", "proc p {} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc up {s} {uplevel 1 $s}\nproc p {} {\n    up $s\n    puts $x\n}\n",
        )],
        "4:10 can't read \"x\": no such variable (line 3 calls \"up\", which may use any variable here)",
        &[(
            "/w/a.tcl",
            "proc up {s} {uplevel 1 $s}\nproc p {} {\n    puts $x\n}\n",
        )],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[
            (
                "/w/a.tcl",
                "source [file join [file dirname [info script]] b.tcl]\nproc p {} {\n    up $s\n    puts $x\n}\n",
            ),
            ("/w/b.tcl", "proc up {s} {uplevel 1 $s}\n"),
        ],
        "4:10 can't read \"x\": no such variable (line 3 calls \"up\", which may use any variable here)",
        &[
            (
                "/w/a.tcl",
                "source [file join [file dirname [info script]] b.tcl]\nproc p {} {\n    up $s\n    puts $x\n}\n",
            ),
            ("/w/b.tcl", "proc up {s} {}\n"),
        ],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[("/w/a.tcl", "proc p $a {\n    puts $x\n}\n")],
        "2:10 can't read \"x\": no such variable (plume can't read the parameters of this body)",
        &[("/w/a.tcl", "proc p {a} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "oo::class create $c {\n    method m {} {puts $x}\n}\n",
        )],
        "2:23 can't read \"x\": no such variable (plume can't name the class of this method)",
        &[(
            "/w/a.tcl",
            "oo::class create c {\n    method m {} {puts $x}\n}\n",
        )],
    ),
    row(
        "unseen-variables",
        "unused-variable",
        &[(
            "/w/a.tcl",
            "proc p {t} {\n    set x [clock seconds]\n    subst $t\n}\n",
        )],
        "2:9 variable \"x\" is set but never read (line 3 substitutes a text that plume can't read)",
        &[(
            "/w/a.tcl",
            "proc p {t} {\n    set x [clock seconds]\n    puts $t\n}\n",
        )],
    ),
    row(
        "unseen-variables",
        "unused-parameter",
        &[("/w/a.tcl", "proc p {x} {\n    eval $c\n}\n")],
        "1:9 parameter \"x\" is never used (line 2 runs a script that plume can't read)",
        &[("/w/a.tcl", "proc p {x} {\n    list\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {s v} {\n    lassign $s {*}$v\n    puts $x\n}\n",
        )],
        "3:10 can't read \"x\": no such variable (line 2 gives \"lassign\" words that plume can't read)",
        &[("/w/a.tcl", "proc p {s v} {\n    puts $x\n}\n")],
    ),
    row(
        "unseen-variables",
        "unknown-variable",
        &[("/w/a.tcl", "proc p {v} {\n    eval {*}$v\n    puts $x\n}\n")],
        "3:10 can't read \"x\": no such variable (line 2 runs a script that plume can't read)",
        &[("/w/a.tcl", "proc p {v} {\n    puts $x\n}\n")],
    ),
    row(
        "tested",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {m} {\n    if {$m} {\n        list\n    } elseif {[info exists x]} {\n        puts $x\n    }\n}\n",
        )],
        "5:14 can't read \"x\": no such variable (line 4 asks whether it exists)",
        &[("/w/a.tcl", "proc p {m} {\n    puts $x\n}\n")],
    ),
    row(
        "class-unknown",
        "unknown-variable",
        &[("/w/a.tcl", "oo::define C {\n    method m {} {puts $x}\n}\n")],
        "2:23 can't read \"x\": no such variable (the class may have variables that plume can't see)",
        &[(
            "/w/a.tcl",
            "oo::class create C {\n    method m {} {puts $x}\n}\n",
        )],
    ),
    row(
        "globals-unknown",
        "unknown-variable",
        &[("/w/a.tcl", "puts $x\n")],
        "1:6 can't read \"x\": no such variable (plume doesn't see every script that may set it)",
        &[
            ("/w/a.tcl", "puts $x\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
    ),
    row(
        "possibly-set",
        "unknown-variable",
        &[("/w/a.tcl", "proc p {} {\n    frob x\n    puts $x\n}\n")],
        "3:10 can't read \"x\": no such variable (line 2 may set it)",
        &[("/w/a.tcl", "proc p {} {\n    frob y\n    puts $x\n}\n")],
    ),
    row(
        "other-interpreter",
        "unknown-variable",
        &[
            ("/w/a.tcl", "interp eval $i {\n    puts $x\n}\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
        "2:10 can't read \"x\": no such variable (line 1 runs it in another interpreter)",
        &[
            ("/w/a.tcl", "puts $x\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
    ),
    row(
        "caught",
        "unknown-variable",
        &[
            ("/w/a.tcl", "catch {puts $x}\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
        "1:13 can't read \"x\": no such variable (\"catch\" on line 1 catches the error)",
        &[
            ("/w/a.tcl", "puts $x\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
    ),
    row(
        "guarded",
        "unknown-variable",
        &[
            ("/w/a.tcl", "if {[info exists y]} {\n    puts $x\n}\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
        "2:10 can't read \"x\": no such variable (line 1 asks whether a variable exists)",
        &[
            ("/w/a.tcl", "puts $x\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
    ),
    row(
        "tested",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    if {[info exists x]} {puts $x}\n}\n",
        )],
        "2:32 can't read \"x\": no such variable (line 2 asks whether it exists)",
        &[("/w/a.tcl", "proc p {} {\n    if {1} {puts $x}\n}\n")],
    ),
    row(
        "set-together",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    frob\n    if {[info exists y]} {puts $x}\n}\n",
        )],
        "3:32 can't read \"x\": no such variable (\"frob\" on line 2 may set it with the variable that is tested)",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    if {[info exists y]} {puts $x}\n}\n",
        )],
    ),
    row(
        "named-elsewhere",
        "unknown-variable",
        &[
            (
                "/w/a.tcl",
                "source $f\nset clock_period a\nputs $clock_perod\n",
            ),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\nset clock_perod 1\n",
            ),
        ],
        "3:6 can't read \"clock_perod\": no such variable; did you mean \"clock_period\"? (another file has a variable of this name)",
        &[
            (
                "/w/a.tcl",
                "source $f\nset clock_period a\nputs $clock_perod\n",
            ),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
    ),
    row(
        "sourced-in-proc",
        "unknown-variable",
        &[
            ("/w/a.tcl", "set clock_period a\nputs $clock_perod\n"),
            (
                "/w/main.tcl",
                "proc go {} {source [file join [file dirname [info script]] a.tcl]}\n",
            ),
        ],
        "2:6 can't read \"clock_perod\": no such variable; did you mean \"clock_period\"? (a proc sources this file, and may set it)",
        &[("/w/a.tcl", "set clock_period a\nputs $clock_perod\n")],
    ),
    row(
        "dict-with",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {d} {\n    set clock_period a\n    dict with d {\n        puts $clock_perod\n    }\n}\n",
        )],
        "4:14 can't read \"clock_perod\": no such variable; did you mean \"clock_period\"? (line 3 sets a variable for each key of a dictionary)",
        &[(
            "/w/a.tcl",
            "proc p {d} {\n    set clock_period a\n    eval $c\n    puts $clock_perod\n}\n",
        )],
    ),
    row(
        "set-in-callers",
        "unknown-variable",
        &[
            (
                "/w/a.tcl",
                "source [file join [file dirname [info script]] b.tcl]\nproc p {c} {\n    eval $c\n    set clock_period a\n    puts $clock_perod\n}\n",
            ),
            ("/w/b.tcl", "proc up {} {uplevel 1 {set clock_perod 1}}\n"),
        ],
        "5:10 can't read \"clock_perod\": no such variable; did you mean \"clock_period\"? (a proc may set it in its caller)",
        &[
            (
                "/w/a.tcl",
                "source [file join [file dirname [info script]] b.tcl]\nproc p {c} {\n    eval $c\n    set clock_period a\n    puts $clock_perod\n}\n",
            ),
            ("/w/b.tcl", ""),
        ],
    ),
    row(
        "set-again",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x 1\n    unset x\n    frob x\n    puts $x\n}\n",
        )],
        "5:10 can't read \"x\": no such variable; it is unset above (line 4 may set it after that)",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x 1\n    unset x\n    puts $x\n}\n",
        )],
    ),
    row(
        "set-again",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x 1\n    unset x\n    frob\n    puts $x\n}\n",
        )],
        "5:10 can't read \"x\": no such variable; it is unset above (line 4 may set it after that)",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x 1\n    frob\n    unset x\n    puts $x\n}\n",
        )],
    ),
    row(
        "caught",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x 1\n    unset x\n    catch {puts $x}\n}\n",
        )],
        "4:17 can't read \"x\": no such variable; it is unset above (\"catch\" on line 4 catches the error)",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x 1\n    unset x\n    puts $x\n}\n",
        )],
    ),
    row(
        "guarded",
        "possibly-unset-variable",
        &[(
            "/w/a.tcl",
            "proc p {a} {\n    if {$a} {set x 1}\n    if {[info exists y]} {puts $x}\n}\n",
        )],
        "3:32 \"x\" may be unset here (line 3 asks whether a variable exists)",
        &[(
            "/w/a.tcl",
            "proc p {a} {\n    if {$a} {set x 1}\n    puts $x\n}\n",
        )],
    ),
    row(
        "may-be-read",
        "unused-variable",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x [clock seconds]\n    frob x\n}\n",
        )],
        "2:9 variable \"x\" is set but never read (line 3 may read it)",
        &[(
            "/w/a.tcl",
            "proc p {} {\n    set x [clock seconds]\n    frob y\n}\n",
        )],
    ),
    row(
        "may-be-read",
        "unused-parameter",
        &[("/w/a.tcl", "proc p {x} {\n    frob {$x}\n}\n")],
        "1:9 parameter \"x\" is never used (line 2 may read it)",
        &[("/w/a.tcl", "proc p {x} {\n    frob y\n}\n")],
    ),
    row(
        "linked-by-callee",
        "unused-variable",
        &[(
            "/w/a.tcl",
            "proc up {} {upvar 1 x v; puts $v}\nproc p {cmd} {\n    set x [clock seconds]\n    $cmd\n}\n",
        )],
        "3:9 variable \"x\" is set but never read (line 4 calls a computed command, which may read it)",
        &[(
            "/w/a.tcl",
            "proc p {cmd} {\n    set x [clock seconds]\n    $cmd\n}\n",
        )],
    ),
    row(
        "caught",
        "unknown-variable",
        &[(
            "/w/a.tcl",
            "set clock_period 2\ncatch {puts $::clock_perod}\n",
        )],
        "2:13 can't read \"::clock_perod\": no such variable; did you mean \"::clock_period\"? (\"catch\" on line 2 catches the error)",
        &[("/w/a.tcl", "set clock_period 2\nputs $::clock_perod\n")],
    ),
    row(
        "named-elsewhere",
        "unknown-variable",
        &[
            ("/w/a.tcl", "set clock_period 2\nputs $::clock_perod\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\nset clock_perod 1\n",
            ),
        ],
        "2:6 can't read \"::clock_perod\": no such variable; did you mean \"::clock_period\"? (another file has a variable of this name)",
        &[
            ("/w/a.tcl", "set clock_period 2\nputs $::clock_perod\n"),
            (
                "/w/main.tcl",
                "source [file join [file dirname [info script]] a.tcl]\n",
            ),
        ],
    ),
];

const TABLES: &[&[Row]] = &[COMMANDS, NAMES, CALLS, VARIABLES];

fn context(files: &[(&str, &str)]) -> FileContext {
    let paths: Vec<PathBuf> = files.iter().map(|(path, _)| PathBuf::from(path)).collect();
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        ..WorkspaceOptions::default()
    };
    let workspace = Workspace::build(&mut MemoryHost::new(files), &paths, &options);
    workspace.context(Path::new(files[0].0))
}

/// What `rule` alone finds in the first of `files`, and where it is quiet.
fn explained(files: &[(&str, &str)], rule: &str) -> Explained {
    let options = options_with(RuleSet::only(rule));
    explain_in(files[0].1, &REGISTRY, &options, &context(files))
}

fn shown(src: &str, q: &Quiet) -> String {
    let place = position(src, q.range.start());
    format!("{place} {} ({})", q.message, q.reason)
}

/// What is wrong with a row, if anything is.
fn problem(row: &Row) -> Option<String> {
    let src = row.unsure[0].1;
    let got = explained(row.unsure, row.rule);
    let Some(at) = got.quiet.iter().find(|q| shown(src, q) == row.quiet) else {
        let quiet: Vec<String> = got.quiet.iter().map(|q| shown(src, q)).collect();
        return Some(format!("it is quiet at {quiet:#?}"));
    };
    if at.doubt != row.doubt {
        return Some(format!("the reason is {}", at.doubt));
    }
    // Without the cause.
    let got = explained(row.sure, row.rule);
    let found = got.findings.iter().any(|d| d.message == at.message);
    if !found || got.quiet.iter().any(|q| q.message == at.message) {
        return Some(format!("without the cause: {got:#?}"));
    }
    None
}

#[test]
fn each_reason() {
    let problems: Vec<String> = TABLES
        .iter()
        .copied()
        .flatten()
        .filter_map(|row| {
            let problem = problem(row)?;
            Some(format!("{}: {}\n{problem}", row.doubt, row.unsure[0].1))
        })
        .collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// What plume knows to be right is no doubt: a call of a proc of another file, a
/// package that is required before, a proc that takes the arguments.
#[test]
fn what_is_known_gives_no_reason() {
    for (rule, files) in [
        (
            "unknown-command",
            &[
                ("/w/a.tcl", SOURCED),
                ("/w/b.tcl", "proc f {a} {}\nload x.so\n"),
            ][..],
        ),
        (
            "command-before-require",
            &[
                (
                    "/w/a.tcl",
                    "package require foo\neval $x\nfoo::run\npackage require foo\n",
                ),
                (
                    "/w/foo/pkgIndex.tcl",
                    "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]\n",
                ),
                ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
            ],
        ),
        (
            "command-args",
            &[(
                "/w/a.tcl",
                "interp eval $i {f 1}\ncatch {puts a}\nproc f {a} {}\n",
            )],
        ),
        (
            "redefined-builtin",
            &[("/w/a.tcl", "if {$x} {proc f {} {}}\n")],
        ),
        // A global that a visible file sets, though others may set more.
        (
            "unknown-variable",
            &[(
                "/w/a.tcl",
                "source [exec x]\nproc init {} {global v; set v 1}\ninit\nputs $v\n",
            )],
        ),
        (
            "unknown-variable",
            &[("/w/a.tcl", "source [exec x]\nset ::v 1\nputs $v\n")],
        ),
        (
            "unknown-variable",
            &[(
                "/w/a.tcl",
                "source [exec x]\nnamespace eval n {variable v 1}\nnamespace eval n {puts $v}\n",
            )],
        ),
        (
            "unknown-variable",
            &[
                ("/w/a.tcl", "source [exec x]\nsource b.tcl\nputs $v\n"),
                ("/w/b.tcl", "set v 1\n"),
            ],
        ),
        (
            "unknown-variable",
            &[(
                "/w/pkgIndex.tcl",
                "source [exec x]\npackage ifneeded foo 1 [list source $dir/foo.tcl]\n",
            )],
        ),
    ] {
        assert_eq!(explained(files, rule).quiet, [], "{rule}");
    }
}

/// What a mode doesn't report isn't explained: in `standard`, the commands of a
/// tool give no line.
#[test]
fn what_the_mode_does_not_report() {
    let quiet = |mode| {
        let none: [&str; 0] = [];
        let options = options_with(RuleSet::for_mode(mode, &none, &none).unwrap());
        let src = "source $file\nfrob x\ncatch {foreahc a b c}\n";
        let files = [("/w/a.tcl", src)];
        let got = explain_in(src, &REGISTRY, &options, &context(&files));
        let names = got.quiet.iter().filter(|q| q.rule == "unknown-command");
        names
            .map(|q| position(src, q.range.start()))
            .collect::<Vec<_>>()
    };
    assert_eq!(quiet(Mode::Minimal), [] as [&str; 0]);
    assert_eq!(quiet(Mode::Standard), ["3:8"]);
    assert_eq!(quiet(Mode::Strict), ["2:1", "3:8"]);
}

#[test]
fn every_reason_has_a_row() {
    let rows: BTreeSet<&str> = TABLES.iter().copied().flatten().map(|r| r.doubt).collect();
    assert_eq!(rows, DOUBTS.iter().copied().collect());
}

/// A rule asks the context whether plume is sure, and never looks itself at
/// what makes plume unsure: then no reason would be kept. The context's fields
/// are private to it; these are the model's.
#[test]
fn no_rule_doubts_by_itself() {
    const ASKED_BY_THE_CONTEXT: [&str; 8] = [
        ".foreign",
        ".guarded",
        ".dynamic_writes",
        ".dynamic_reads",
        ".reconfigured",
        ".conditional",
        ".possible_commands",
        "FileContext",
    ];
    let rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/rules");
    let mut read = 0;
    for entry in fs::read_dir(rules).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        read += 1;
        for (at, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or_default();
            for asked in ASKED_BY_THE_CONTEXT {
                let place = format!("{}:{}", path.display(), at + 1);
                assert!(
                    !code.contains(asked),
                    "{place}: {asked} is a claim's to ask"
                );
            }
        }
    }
    assert!(read > 30, "{read} files read");
}

/// What isn't reported for another cause than a doubt isn't explained.
#[test]
fn what_is_never_reported() {
    const QUIET: &str = "catch {incr n abc}\n";
    let quiet = |src: &str, rule: &str| explained(&[("/w/a.tcl", src)], rule).quiet.len();
    assert_eq!(quiet(QUIET, "command-args"), 1);
    assert_eq!(quiet(QUIET, "expr-syntax"), 0);
    assert_eq!(
        quiet("catch {incr n abc} ;# noqa: command-args\n", "command-args"),
        0
    );
    assert_eq!(
        quiet("# plume: noqa-file\ncatch {incr n abc}\n", "command-args"),
        0
    );
    assert_eq!(
        quiet("if 0 {\n    catch {incr n abc}\n}\n", "command-args"),
        0
    );
}

fn agrees(text: &str) {
    let options = LintOptions {
        rules: RuleSet::for_mode(Mode::Strict, &[] as &[&str], &[] as &[&str]).unwrap(),
        ..LintOptions::default()
    };
    let files = [("/w/a.tcl", text), ("/w/b.tcl", SOURCE_B)];
    let context = context(&files);
    let explained = explain_in(text, &REGISTRY, &options, &context);
    assert_eq!(
        explained.findings,
        lint_in(text, &REGISTRY, &options, &context)
    );
    for q in &explained.quiet {
        assert!(DOUBTS.contains(&q.doubt), "{q:?}");
        let same = |rule, range| rule == q.rule && range == q.range;
        assert!(
            !explained.findings.iter().any(|d| same(d.rule, d.range)),
            "{q:?}"
        );
        assert_eq!(
            explained
                .quiet
                .iter()
                .filter(|p| same(p.rule, p.range))
                .count(),
            1
        );
    }
    let alone = explain_in(text, &REGISTRY, &options, &FileContext::standalone());
    assert_eq!(alone.findings, lint(text, &REGISTRY, &options));
}

proptest! {
    #[test]
    fn explaining_changes_no_finding(text in TCL_SOURCE) {
        agrees(&text);
    }

    #[test]
    fn explaining_changes_no_finding_of_tokens(text in token_soup()) {
        agrees(&text);
    }
}
