//! The Rust handlers for the irregular commands: `if`, `switch`, `try`,
//! `foreach`, the variable commands, `dict`, `after` and `TclOO` definitions.

mod common;

use common::{b, bd, registry, shapes};
use plume_signatures::{Level, Registry, level};
use plume_syntax::Dialect;
use proptest::prelude::*;

fn fixture() -> Registry {
    registry(include_str!("data/handlers.toml"))
}

/// The level spellings of tclsh 8.6.17, read with `uplevel $lv {set x}`
/// two frames deep: `TclObjGetFrame` takes an optional `#`, then a
/// `Tcl_GetInt` integer of at least 0.
#[test]
fn levels_tcl_reads() {
    let levels: &[(Level, &[&str])] = &[
        (
            Level::Relative(1),
            &[
                "1", "0x1", "0X1", "+1", "01", " 1", "1 ", "\t1", "\n1", " +1 ", "0b1", "0B1",
                "0o1", "0O1",
            ],
        ),
        (
            Level::Absolute(0),
            &["#0", "#00", "#0x0", "#+0", "#-0", "# 0", "#\t0"],
        ),
        (Level::Relative(0), &["0", "00", "-0", "+0"]),
        // Octal: tclsh finds no frame that high.
        (Level::Relative(8), &["010"]),
        (Level::Relative(2), &["2", "0x2", "+2", "02"]),
        (Level::Absolute(3), &["#3", "#0b11"]),
    ];
    for (expected, spellings) in levels {
        for text in *spellings {
            assert_eq!(level(text), Some(*expected), "{text:?}");
        }
    }
    // `bad level` in tclsh, or not a level at all, so that the word starts
    // the script.
    for text in [
        "1.0",
        "1a",
        "08",
        "0x",
        "0x1g",
        "0d1",
        "1_0",
        "1e0",
        "#",
        "#x",
        "#-1",
        "x1",
        "9999999999",
        "99999999999999999999999",
        "-1",
        "+ 1",
        "+",
        "",
        " ",
    ] {
        assert_eq!(level(text), None, "{text:?}");
    }
    let reg = fixture();
    let table: &[(&str, &str)] = &[
        (r"upvar 0x1 a b", "cmd value value var:n+"),
        (r"upvar #0x0 a b", "cmd value value var:n+"),
        (r"uplevel 0x1 {a}", "cmd value script:caller"),
        (r"uplevel #0x0 {a}", "cmd value script:global"),
    ];
    for (src, expected) in table {
        assert_eq!(bd(&reg, Dialect::Tcl, src), *expected, "{src}");
    }
}

const HANDLER_ROWS: &[(&str, &str)] = &[
    (r"if {$x} {a}", "cmd expr script"),
    (
        r"if {$x} then {a} elseif {$y} {b} else {c}",
        "cmd expr kw script kw expr script kw script",
    ),
    (r"if {$x} {a} {c}", "cmd expr script script"),
    (
        r"if {$x} {a} elsif {$y} {b}",
        "cmd ? ? ? ? ? | wrong-args@3",
    ),
    (r"if {$x}", "cmd ? | wrong-args@-"),
    (r"if {$x} {a} else", "cmd ? ? ? | wrong-args@-"),
    (r"if {$x} {a} $kw {b}", "cmd ? ? ? ? | dynamic"),
    (r"switch $x {a {b}}", "cmd value arms"),
    (r"switch -glob -- $x {a {b}}", "cmd opt -- value arms"),
    (
        r"switch -exact $x a {b} c -",
        "cmd opt value value script value value",
    ),
    (
        r"switch -matchvar m -regexp $x {a {b}}",
        "cmd opt optval:var:w+ opt value arms",
    ),
    (r"switch -x {a {b}}", "cmd value arms"),
    (r"switch -- -x {a {b}}", "cmd -- value arms"),
    (r"switch -bogus $x {}", "cmd ? ? ? | unknown-option@1"),
    (r"switch $x a {b} c", "cmd ? ? ? ? | wrong-args@-"),
    (r"switch $x", "cmd ? | wrong-args@-"),
    (
        r"try {a} on error {m o} {b} trap {X} {m} {c} finally {d}",
        "cmd script kw code varlist:w+ script kw value varlist:w+ script kw script",
    ),
    (
        r"try {a} on error {m} -",
        "cmd script kw code varlist:w+ value",
    ),
    (r"try {a} on error {m}", "cmd ? ? ? ? | wrong-args@-"),
    (
        r"try {a} finally {d} on error {m} {b}",
        "cmd ? ? ? ? ? ? ? | wrong-args@4",
    ),
    (r"try {a} catch {b}", "cmd ? ? ? | wrong-args@2"),
    (
        r"foreach {a b} $l c $m {b}",
        "cmd varlist:w+ value varlist:w+ value script",
    ),
    (r"lmap x $l {b}", "cmd varlist:w+ value script"),
    (r"foreach x $l y {b}", "cmd ? ? ? ? | wrong-args@-"),
    (
        r"variable a 1 b 2 c",
        "cmd var:w+ value var:w+ value var:n+",
    ),
    (r"variable", "cmd | wrong-args@-"),
    (r"upvar a b", "cmd value var:n+"),
    (r"upvar 1 a b c d", "cmd value value var:n+ value var:n+"),
    (r"upvar #0 a b", "cmd value value var:n+"),
    (r"upvar $l a b", "cmd value value var:n+"),
    (r"upvar 1 a", "cmd ? ? | wrong-args@-"),
    (r"uplevel {a}", "cmd script:caller"),
    (r"uplevel 1 {a}", "cmd value script:caller"),
    (r"uplevel #0 {a}", "cmd value script:global"),
    (r"uplevel 1 a b", "cmd value value value"),
    (r"uplevel a b", "cmd value value"),
    (r"uplevel $l {a}", "cmd ? ? | dynamic"),
    (r"uplevel 1", "cmd ? | wrong-args@-"),
    (
        r"dict update d k v {b}",
        "cmd sub var:rw+ value var:w+ script",
    ),
    (r"dict update d k {b}", "cmd sub ? ? ? | wrong-args@-"),
    (
        r"dict filter $d script {k v} {b}",
        "cmd sub dict kw varlist:w+ script",
    ),
    (
        r"dict filter $d scr {k v} {b}",
        "cmd sub dict kw varlist:w+ script",
    ),
    (r"dict filter $d key a b", "cmd sub dict kw value value"),
    (
        r"dict filter $d bogus",
        "cmd sub ? ? | unknown-subcommand@3",
    ),
    (r"after 100", "cmd value"),
    (r"after 100 {a}", "cmd value script:global"),
    (r"after 100 a b", "cmd value value value"),
    (r"after idle {a}", "cmd sub script:global"),
    (r"after in", "cmd sub"),
    (r"after i", "cmd ? | ambiguous-subcommand@1"),
    (r"after $ms {a}", "cmd ? ? | dynamic"),
    (r"after {}", "cmd ? | unknown-subcommand@1"),
    (
        r"namespace upvar ns a b c d",
        "cmd sub value value var:n+ value var:n+",
    ),
    (r"namespace upvar ns a", "cmd sub ? ? | wrong-args@-"),
    (r"namespace upvar ::", "cmd sub value"),
    (r"namespace upvar", "cmd sub | wrong-args@-"),
    (r"oo::define C {method m {} {}}", "cmd value oo-define"),
    (
        r"oo::define C method m {a} {b}",
        "cmd value sub value params script:proc",
    ),
    (
        r"oo::define C meth m {a} {b}",
        "cmd value sub value params script:proc",
    ),
    (r"oo::define C bogus x", "cmd ? ? ? | unknown-subcommand@2"),
    (r"oo::define C", "cmd ? | wrong-args@-"),
    (
        r"oo::objdefine o {method m {} {}}",
        "cmd value oo-objdefine",
    ),
];

#[test]
fn handler_table() {
    let reg = fixture();
    for (src, expected) in HANDLER_ROWS {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

#[test]
fn handler_edge_cases() {
    let reg = fixture();
    let table: &[(&str, &str)] = &[
        // An expanded word anywhere in the handler's range abstains.
        (r"if {*}$c {a}", "cmd ? ? | dynamic"),
        (r"foreach x {*}$l {b}", "cmd ? ? ? | dynamic"),
        // A nested definition command that fails takes the whole call down.
        (r"oo::define C method m {a}", "cmd ? ? ? ? | wrong-args@-"),
        (r"oo::define C $m x", "cmd ? ? ? | dynamic"),
        (r"oo::define C m x", "cmd ? ? ? | wrong-args@-"),
        (r"oo::objdefine o", "cmd ? | wrong-args@-"),
        (
            r"oo::objdefine o meth m {} {}",
            "cmd value sub value params script:proc",
        ),
        (
            r"oo::define C self {method m {} {}}",
            "cmd value sub oo-objdefine",
        ),
        (
            r"oo::define C self method m {} {}",
            "cmd value sub sub value params script:proc",
        ),
        (r"oo::define C self", "cmd value oo-define"),
        (r"try", "cmd | wrong-args@-"),
        (r"try {a} $k {b}", "cmd ? ? ? | dynamic"),
        (r"if", "cmd | wrong-args@-"),
        (r"after", "cmd | wrong-args@-"),
        (r"after cancel", "cmd ? | wrong-args@-"),
        (r"after cancel a b", "cmd sub value value"),
        (r"after info", "cmd sub"),
        (r"after info a", "cmd sub value"),
        (r"after info a b", "cmd ? ? ? | wrong-args@3"),
        (r"after idle a b", "cmd sub value value"),
        (r"after bogus", "cmd ? | unknown-subcommand@1"),
        (r"dict filter $d", "cmd sub ? | wrong-args@-"),
        (
            r"dict filter $d script {k v}",
            "cmd sub ? ? ? | wrong-args@-",
        ),
        (r"dict filter $d $t a", "cmd sub ? ? ? | dynamic"),
        // The shared option scanner: a required-looking `-` value is a value.
        (r"switch -nocase $x {a {b}}", "cmd opt value arms"),
        (r"switch -matchvar", "cmd ? | wrong-args@-"),
        (r"switch $o $x {a {b}}", "cmd value value script"),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

/// The clauses of `if`. tclsh 8.6.17 accepts each row without an error and
/// rejects the others: `no script following`, `no expression after`, or
/// `extra words after "else" clause`, which is reported at the clause.
#[test]
fn if_clauses() {
    let reg = fixture();
    let table: &[(&str, &str)] = &[
        // `then` is optional after each condition.
        (r"if {$x} then {a}", "cmd expr kw script"),
        (
            r"if {$x} {a} elseif {$y} then {b}",
            "cmd expr script kw expr kw script",
        ),
        (
            r"if {$x} {a} elseif {$y} {b} {c}",
            "cmd expr script kw expr script script",
        ),
        (r"if {$x} {a} {}", "cmd expr script script"),
        // A keyword is read by its value, however it is quoted.
        (r#"if {$x} {a} "else" {b}"#, "cmd expr script kw script"),
        (r"if {$x} {a} {else} {b}", "cmd expr script kw script"),
        // Where a script must come, a keyword is one.
        (r"if {$x} then then", "cmd expr kw script"),
        (r"if {$x} {a} else else", "cmd expr script kw script"),
        (r"if {$x} else {b}", "cmd expr script script"),
        // Conditions and scripts may be computed, a clause word may not.
        (r"if $x $s else $t", "cmd expr script kw script"),
        (
            r"if {$x} {a} elseif $y {b}",
            "cmd expr script kw expr script",
        ),
        (r"if {$x} {a} $s", "cmd ? ? ? | dynamic"),
        (r"if {$x} {a} {*}$rest", "cmd ? ? ? | dynamic"),
        // Something is missing.
        (r"if {$x} then", "cmd ? ? | wrong-args@-"),
        (r"if {$x} {a} elseif", "cmd ? ? ? | wrong-args@-"),
        (r"if {$x} {a} elseif {$y}", "cmd ? ? ? ? | wrong-args@-"),
        (
            r"if {$x} {a} elseif {$y} then",
            "cmd ? ? ? ? ? | wrong-args@-",
        ),
        // Something is left over.
        (r"if {$x} {a} {b} {c}", "cmd ? ? ? ? | wrong-args@3"),
        (r"if {$x} {a} then {b}", "cmd ? ? ? ? | wrong-args@3"),
        (r"if {$x} {a} else then {b}", "cmd ? ? ? ? ? | wrong-args@3"),
        (r"if {$x} {a} else $s {b}", "cmd ? ? ? ? ? | wrong-args@3"),
        (
            r"if {$x} {a} else {b} elseif {$y} {c}",
            "cmd ? ? ? ? ? ? ? | wrong-args@3",
        ),
        (
            r"if {$x} {a} elseif {$y} {b} elsif {$z} {c}",
            "cmd ? ? ? ? ? ? ? ? | wrong-args@6",
        ),
        // A literal condition rules arms out.
        (r"if 0 {a} else {b}", "cmd expr dead-script kw script"),
        (r"if yes {a} {b}", "cmd expr script dead-script"),
        (
            r"if 1 {a} elseif {$y} {b} else {c}",
            "cmd expr script kw dead-expr dead-script kw dead-script",
        ),
        (
            r"if {$x} {a} elseif 0 {b} else {c}",
            "cmd expr script kw expr dead-script kw script",
        ),
        (
            r"if {$x} {a} elseif 1 {b} else {c}",
            "cmd expr script kw expr script kw dead-script",
        ),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

#[test]
fn define_dialect_table() {
    let reg = fixture();
    let table: &[(&str, &str)] = &[
        (r"self {method m {} {}}", "cmd oo-objdefine"),
        (r"self method m {} {}", "cmd sub value params script:proc"),
        (r"self", "cmd"),
        (r"method m {a} {b}", "cmd value params script:proc"),
        (r"puts x", "cmd value"),
    ];
    for (src, expected) in table {
        assert_eq!(bd(&reg, Dialect::OoDefine, src), *expected, "src: {src}");
    }
}

const TCL_SOURCE: &str =
    r#"(?:[ a-z0-9A-FUxé😀$\\\[\]{}"\;#\n\r\t\x0b\x0c()*:-]|\{\*\}|\$\{){0,300}"#;

const NAMES: &[&str] = &[
    "if",
    "switch",
    "try",
    "foreach",
    "lmap",
    "variable",
    "upvar",
    "uplevel",
    "after",
    "dict update",
    "dict filter",
    "namespace upvar",
    "oo::define",
    "oo::objdefine",
    "oo::define::self",
];

proptest! {
    #[test]
    fn handlers_never_panic(src in TCL_SOURCE) {
        let reg = fixture();
        for name in NAMES {
            let words = shapes(&format!("{name} {src}"));
            for dialect in [Dialect::Tcl, Dialect::OoDefine, Dialect::OoObjDefine] {
                if let Some(binding) = reg.bind(dialect, &words) {
                    prop_assert_eq!(binding.roles.len(), words.len());
                }
            }
        }
    }
}
