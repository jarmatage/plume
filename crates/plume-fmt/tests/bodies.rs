//! Formatting of nested scripts: braced bodies and command substitutions.

mod common;

use std::thread;

use common::{REGISTRY, check_fmt, format};
use plume_fmt::FormatOptions;

#[test]
fn bodies_table() {
    let rows: &[(&str, &str)] = &[
        (
            "proc p {} {\nset x 1\n  set y 2\n}\n",
            "proc p {} {\n    set x 1\n    set y 2\n}\n",
        ),
        (
            "if {$a} {\nif {$b} {\nputs x\n}\n}\n",
            "if {$a} {\n    if {$b} {\n        puts x\n    }\n}\n",
        ),
        (
            "if {$a} {\n\n\n    x\n\n\n    y\n\n}\n",
            "if {$a} {\n    x\n\n    y\n}\n",
        ),
        ("catch { close $f }", "catch {close $f}\n"),
        ("if {$x} {   }", "if {$x} { }\n"),
        ("if {$x} {a; b}", "if {$x} {\n    a\n    b\n}\n"),
        ("if {$x} {a ;# c}", "if {$x} {a ;# c}\n"),
        (
            "proc p {} { set a 1\n    set b 2 }\n",
            "proc p {} {set a 1\n    set b 2}\n",
        ),
        (
            "if {$x} {\n    a\n} else {\n    b\n}\n",
            "if {$x} {\n    a\n} else {\n    b\n}\n",
        ),
        (
            "proc p {} {\n# c\n  set x 1\n}\n",
            "proc p {} {\n    # c\n    set x 1\n}\n",
        ),
        (
            "namespace eval ns {\nproc p {} {\nreturn 1\n}\n}\n",
            "namespace eval ns {\n    proc p {} {\n        return 1\n    }\n}\n",
        ),
        ("set x [list \\\n  a b]\n", "set x [list \\\n    a b]\n"),
        ("set x [\nfoo a\n]\n", "set x [\n    foo a\n]\n"),
        ("set x [ foo a ]", "set x [foo a]\n"),
        ("puts \"[ foo  a ]\"", "puts \"[foo a]\"\n"),
        ("set r [catch {\nfoo\n}]\n", "set r [catch {\n    foo\n}]\n"),
        (
            "set r [\ncatch {\nfoo\n}]\n",
            "set r [\n    catch {\n        foo\n    }]\n",
        ),
        (
            "if {$x} \\\n{\nb\n}\n",
            "if {$x} \\\n    {\n        b\n    }\n",
        ),
        (
            "proc p {} {\nset d {\n  a\n    b\n}\n}\n",
            "proc p {} {\n    set d {\n  a\n    b\n}\n}\n",
        ),
        (
            "proc p {} {\nmy_tool {\n  set x 1\n}\n}\n",
            "proc p {} {\n    my_tool {\n  set x 1\n}\n}\n",
        ),
        // Review Focus 2: a wrongly called or dynamic command's braced words
        // are not re-parsed, so they stay byte for byte.
        (
            "proc p {a} {\nbody\n} extra\n",
            "proc p {a} {\nbody\n} extra\n",
        ),
        ("if {*}$c {\nx\n}\n", "if {*}$c {\nx\n}\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Command substitutions are formatted wherever they appear, also inside
/// an expression, and a body with nothing but blank lines in it keeps one
/// line break.
#[test]
fn more_bodies() {
    let rows: &[(&str, &str)] = &[
        ("if {[ foo  a ]} {x}", "if {[foo a]} {x}\n"),
        ("proc p {} {\n\n}\n", "proc p {} {\n}\n"),
        ("set x [\n]\n", "set x []\n"),
        (
            "apply {{x} {\nreturn $x\n}} 1\n",
            "apply {{x} {\n    return $x\n}} 1\n",
        ),
        ("if {$x} {a; b ;# c}", "if {$x} {\n    a\n    b ;# c\n}\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// A blank body stays blank and an empty one empty: Tcl deletes a constructor,
/// a destructor or a file handler whose script is the empty string, and keeps
/// one that holds a space.
#[test]
fn blank_bodies_do_not_become_empty() {
    let rows: &[(&str, &str)] = &[
        (
            "oo::class create C {\n  constructor  {} {\n  }\n  destructor {\n\n\n  }\n}\n",
            "oo::class create C {\n    constructor {} {\n    }\n    destructor {\n    }\n}\n",
        ),
        (
            "oo::define C constructor {} {\n}\n",
            "oo::define C constructor {} {\n}\n",
        ),
        (
            "oo::define C destructor {  }",
            "oo::define C destructor { }\n",
        ),
        ("oo::define C destructor {}", "oo::define C destructor {}\n"),
        (
            "oo::define C destructor {;}",
            "oo::define C destructor { }\n",
        ),
        ("fileevent $f readable {\t}", "fileevent $f readable { }\n"),
        ("while 1 {\n ;\n}", "while 1 {\n}\n"),
        ("switch $x {a { } b {\n}}", "switch $x {a { } b {\n}}\n"),
        ("set r [catch { }]", "set r [catch { }]\n"),
        ("if {$x} {\r\n\r\n}\r\n", "if {$x} {\r\n}\r\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Ruling R6: a continuation right after a body's opener, or right before
/// its closer, keeps its line break (no line is joined):
/// `\` and a newline one level in after the opener, ` \` and a newline at
/// the opener's level before the closer.
#[test]
fn continuations_next_to_brackets() {
    let rows: &[(&str, &str)] = &[
        (
            "set x [list \\\n a \\\n]\n",
            "set x [list \\\n    a \\\n]\n",
        ),
        (
            "set opts [list \\\n    -a 1 \\\n    -b 2 \\\n]\n",
            "set opts [list \\\n    -a 1 \\\n    -b 2 \\\n]\n",
        ),
        ("set x [\\\ncmd a]\n", "set x [\\\n    cmd a]\n"),
        (
            "set x [\\\n  cmd a \\\n  ]\n",
            "set x [\\\n    cmd a \\\n]\n",
        ),
        (
            "foo [list \\\n a \\\n] b\n",
            "foo [list \\\n    a \\\n] b\n",
        ),
        (
            "proc p {} {\nset x [list \\\n-a 1 \\\n]\n}\n",
            "proc p {} {\n    set x [list \\\n        -a 1 \\\n    ]\n}\n",
        ),
        ("proc p {} {\\\n  a\n}\n", "proc p {} {\\\n    a\n}\n"),
        ("if {$x} {a \\\n}", "if {$x} {a \\\n}\n"),
        ("if {$x} {\\\n  a}", "if {$x} {\\\n    a}\n"),
        // A needless `;` between the continuation and the closer goes; the
        // line break stays, as nothing is left dangling.
        ("if {$x} {a \\\n ;}", "if {$x} {a \\\n}\n"),
        ("if {$x} {a ; \\\n}", "if {$x} {a \\\n}\n"),
        // A newline already breaks the line: blank lines at the body's
        // start and end go as usual.
        ("if {$x} {\\\n\n  a\n}", "if {$x} {\n    a\n}\n"),
        ("if {$x} {a \\\n\n}", "if {$x} {a\n}\n"),
        // A blank body keeps a line break, an empty substitution doesn't, and a
        // one-line body with several commands splits, whatever continuations
        // they have.
        ("if {$x} {\\\n}", "if {$x} {\n}\n"),
        ("set x [\\\n]", "set x []\n"),
        ("if {$x} {\\\n a; b \\\n}", "if {$x} {\n    a\n    b\n}\n"),
    ];
    for &(input, expected) in rows {
        check_fmt(input, expected);
    }
}

/// Ruling R2: once a closer is printed on a line, a later opener on that
/// line opens at the closer's opener level, not at the line's indentation.
/// The `{` here follows `]]` on a line indented one level by the inner
/// substitution, so without the rule the body would be two levels deep.
#[test]
fn closer_resets_effective_level() {
    check_fmt(
        "foreach x [foo [bar\nx]] {\ny\n}\n",
        "foreach x [foo [bar\n    x]] {\n    y\n}\n",
    );
}

/// The deepest nestings the parser accepts format, without overflowing the
/// default 2 MiB thread stack, to output that formats to itself.
#[test]
fn deep_nesting_formats() {
    let inputs = [
        format!("set x {}a{}", "[list ".repeat(250), "]".repeat(250)),
        format!("set x [expr {{{}1}}]", "1 + ".repeat(200)),
    ];
    for input in inputs {
        thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let out = format(&input, &REGISTRY, FormatOptions::default());
                assert!(out.is_ok(), "{out:?}");
                let out = out.unwrap();
                assert_eq!(
                    format(&out, &REGISTRY, FormatOptions::default()).as_deref(),
                    Ok(out.as_str())
                );
            })
            .expect("thread spawns")
            .join()
            .expect("formatting did not panic or overflow");
    }
}
