//! What the next word of a command may be: the subcommands of the deepest
//! ensemble, the options a form still takes, the fixed words of `if` and
//! `try`, and the type of the next positional argument.
//!
//! A row is the words before the one being completed; the cell reads
//! `sub a b | opt -x -y | kw then | arg type`, with the parts that are empty
//! left out, and `-` when there is nothing to offer.

mod common;

use common::{shapes, ty};
use plume_signatures::Registry;
use plume_syntax::Dialect;

fn next(reg: &Registry, src: &str) -> String {
    let Some(n) = reg.next_word(Dialect::Tcl, &shapes(src)) else {
        return "unknown".into();
    };
    let mut parts = Vec::new();
    if !n.subcommands.is_empty() {
        let names: Vec<&str> = n.subcommands.iter().map(|s| s.name.as_str()).collect();
        parts.push(format!("sub {}", names.join(" ")));
    }
    if !n.options.is_empty() {
        parts.push(format!("opt {}", n.options.join(" ")));
    }
    if !n.keywords.is_empty() {
        parts.push(format!("kw {}", n.keywords.join(" ")));
    }
    if let Some(arg) = &n.arg {
        parts.push(format!("arg {}", ty(arg)));
    }
    if parts.is_empty() {
        "-".into()
    } else {
        parts.join(" | ")
    }
}

fn rows(table: &[(&str, &str)]) {
    let reg = Registry::bundled();
    for (src, expected) in table {
        assert_eq!(next(&reg, src), *expected, "{src:?}");
    }
}

#[test]
fn an_ensemble_gives_the_subcommands_of_its_deepest_name() {
    rows(&[
        (
            "string",
            "sub bytelength cat compare equal first index is last length map match range repeat \
             replace reverse tolower totitle toupper trim trimleft trimright wordend wordstart",
        ),
        (
            "info class",
            "sub call constructor definition destructor filters forward instances methods \
             methodtype mixins subclasses superclasses variables",
        ),
        (
            "dict",
            "sub append create exists filter for get incr info keys lappend map merge remove \
             replace set size unset update values with",
        ),
        // A prefix names the subcommand the binder would take.
        (
            "info cl",
            "sub call constructor definition destructor filters forward instances methods methodtype mixins subclasses superclasses variables",
        ),
        // A subcommand that is no ensemble goes on to its arguments.
        ("string length", "arg value"),
        // What names no subcommand, or isn't literal, gives nothing.
        ("string nosuch", "-"),
        ("string $x", "-"),
    ]);
}

#[test]
fn a_form_gives_the_options_it_still_takes() {
    rows(&[
        (
            "lsort",
            "opt -ascii -command -decreasing -dictionary -increasing -index -indices -integer \
             -nocase -real -stride -unique | arg sortlist",
        ),
        (
            "lsort -integer",
            "opt -ascii -command -decreasing -dictionary -increasing -index -indices -nocase \
             -real -stride -unique | arg sortlist",
        ),
        // The value of an option is an argument, not a place for options.
        ("lsort -command", "arg value"),
        (
            "lsort -command cmp",
            "opt -ascii -decreasing -dictionary -increasing -index -indices -integer -nocase -real -stride -unique | arg sortlist",
        ),
        // After the options, the positional argument.
        (
            "lsort -integer -decreasing",
            "opt -ascii -command -dictionary -increasing -index -indices -nocase -real -stride -unique | arg sortlist",
        ),
        ("lsort -integer $list", "-"),
        // `--` ends the options.
        ("regexp --", "arg regexp"),
    ]);
}

#[test]
fn a_form_that_takes_no_option_gives_its_argument() {
    rows(&[
        ("set", "arg var:r"),
        ("set x", "arg value"),
        ("incr", "arg var:rw+"),
        ("incr x", "arg int"),
        ("lappend", "arg var:rw+"),
        ("lappend x", "arg value"),
        ("lappend x 1", "arg value"),
        ("global", "arg var:n+"),
        ("global a", "arg var:n+"),
    ]);
}

#[test]
fn switch_gives_its_options_and_the_string() {
    rows(&[
        (
            "switch",
            "opt -exact -glob -regexp -nocase -matchvar -indexvar | arg value",
        ),
        (
            "switch -glob",
            "opt -exact -glob -regexp -nocase -matchvar -indexvar | arg value",
        ),
        ("switch -matchvar", "arg var:w+"),
        ("switch -glob --", "arg value"),
    ]);
}

#[test]
fn if_gives_then_after_a_condition_and_elseif_and_else_after_a_body() {
    rows(&[
        ("if", "arg expr"),
        ("if {c}", "kw then | arg script"),
        ("if {c} then", "arg script"),
        ("if {c} {b}", "kw elseif else"),
        ("if {c} then {b}", "kw elseif else"),
        ("if {c} {b} elseif", "arg expr"),
        ("if {c} {b} elseif {d}", "kw then | arg script"),
        ("if {c} {b} elseif {d} {e}", "kw elseif else"),
        ("if {c} {b} else", "arg script"),
        ("if {c} {b} else {e}", "-"),
    ]);
}

#[test]
fn try_gives_its_clauses_after_the_body_and_after_a_handler() {
    rows(&[
        ("try", "arg script"),
        ("try {b}", "kw on trap finally"),
        ("try {b} on", "arg value"),
        ("try {b} on error", "arg varlist:w+"),
        ("try {b} on error {e}", "arg script"),
        ("try {b} on error {e} {h}", "kw on trap finally"),
        ("try {b} trap {a b} {e} {h}", "kw on trap finally"),
        ("try {b} finally", "arg script"),
        ("try {b} finally {f}", "-"),
    ]);
}

#[test]
fn an_unknown_command_gives_none() {
    rows(&[
        ("nosuch", "unknown"),
        ("nosuch a b", "unknown"),
        ("$cmd a", "unknown"),
    ]);
}
