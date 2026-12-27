//! The signature of the call a position is in. A row marks the cursor with
//! `§`; the cell is the label with the parameter at the cursor in brackets,
//! or `-` where there is no signature.

mod common;

use std::path::Path;

use common::{REGISTRY, model, ws};
use plume_analysis::{Navigation, SignatureHelp, Workspace};
use plume_syntax::TextSize;
use proptest::prelude::*;

const CURSOR: char = '§';

fn split(text: &str) -> (String, TextSize) {
    let at = text.find(CURSOR).expect("a row has a cursor");
    let mut clean = text.to_owned();
    clean.remove(at);
    (clean, TextSize::try_from(at).unwrap())
}

fn cell(help: Option<SignatureHelp>) -> String {
    let Some(help) = help else {
        return "-".to_owned();
    };
    let mut label = help.label;
    if let Some(at) = help.active {
        label.insert(at.end, ']');
        label.insert(at.start, '[');
    }
    label
}

fn alone(marked: &str) -> String {
    let (text, at) = split(marked);
    let m = model(&text);
    let navigation = Navigation {
        model: &m,
        registry: &REGISTRY,
        path: None,
        workspace: None,
    };
    cell(navigation.signature_at(at))
}

fn rows(table: &[(&str, &str)]) {
    for (marked, expected) in table {
        assert_eq!(alone(marked), *expected, "{marked:?}");
    }
}

#[test]
fn a_call_of_a_proc_marks_the_parameter_tcl_would_bind() {
    rows(&[
        ("proc p {a {b 1} args} {}\np §", "p [a] ?b? ?arg ...?"),
        ("proc p {a {b 1} args} {}\np 1§", "p [a] ?b? ?arg ...?"),
        ("proc p {a {b 1} args} {}\np 1 §", "p a [?b?] ?arg ...?"),
        (
            "proc p {a {b 1} args} {}\np 1 2 3 4 §",
            "p a ?b? [?arg ...?]",
        ),
        ("proc p {a} {}\np 1 §", "p a"),
        ("namespace eval ns { proc p {x} {} }\nns::p §", "ns::p [x]"),
        // Nothing to mark without a word yet.
        ("proc p {a} {}\np§", "-"),
        // Between the commands of a body.
        ("proc p {a} {}\nif 1 {\n    p 1\n    §\n}\n", "-"),
        // In a substitution, and in a body.
        ("proc p {a b} {}\nputs [p 1 §", "p a [b]"),
        ("proc p {a b} {}\nif 1 {\n    p 1 §\n}\n", "p a [b]"),
        // In a braced word of an unknown command, and in an arm that never
        // runs.
        (
            "proc p {a b} {}\nforeach_in_collection x $c {\n    p 1 §\n}\n",
            "p a [b]",
        ),
        ("proc p {a b} {}\nif 0 {\n    p 1 §\n}\n", "p a [b]"),
        ("# p §", "-"),
        ("frobnicate §", "-"),
    ]);
}

#[test]
fn a_bundled_command_marks_the_name_in_its_synopsis() {
    rows(&[
        ("string length §", "string length [string]"),
        ("string range $s §", "string range string [first] last"),
        ("set x [lindex $l §", "lindex list ?[index] ...?"),
        (
            "puts -nonewline stdout §",
            "puts ?-nonewline? ?channelId? [string]",
        ),
        (
            "if {$x} §",
            "if expr1 ?then? body1 elseif expr2 ?then? body2 elseif ... ?else? ?bodyN?",
        ),
    ]);
}

#[test]
fn a_method_and_a_constructor_call_show_their_parameters() {
    let class = "oo::class create C {\n    constructor {x y} {puts c}\n    method m {a {b 2}} {}\n    method run {} {\n        my m 1 §\n    }\n}\n";
    assert_eq!(alone(class), "my m a [?b?]");
    let class =
        "oo::class create C {\n    constructor {x y} {puts c}\n    method m {a {b 2}} {}\n}\n";
    for (call, expected) in [
        ("C new §", "C new [x] y"),
        ("C create o 1 §", "C create o x [y]"),
        ("set o [C new 1 2]\n$o m §", "$o m [a] ?b?"),
        ("C create o 1 2\no m 1 §", "o m a [?b?]"),
    ] {
        assert_eq!(alone(&format!("{class}{call}")), expected, "{call}");
    }
    rows(&[(
        "oo::class create A {\n    constructor {x} {puts a}\n}\noo::class create B {\n    superclass A\n    constructor {} {next §}\n}\n",
        "next [x]",
    )]);
}

#[test]
fn a_proc_of_another_file_is_shown() {
    let lib = "# Adds.\nproc add {a b} {}\n";
    let (main, at) = split("source lib.tcl\nadd 1 §");
    let workspace: Workspace = ws(&[("/w/main.tcl", &main), ("/w/lib.tcl", lib)], &[]);
    let m = model(&main);
    let navigation = Navigation {
        model: &m,
        registry: &REGISTRY,
        path: Some(Path::new("/w/main.tcl")),
        workspace: Some(&workspace),
    };
    let help = navigation.signature_at(at).expect("a signature");
    assert_eq!(help.doc.as_deref(), Some("Adds."));
    assert_eq!(cell(Some(help)), "add a [b]");
}

proptest! {
    #[test]
    fn signature_help_never_panics(text in "[a-z {}\\[\\]$\";\\\\\n]{0,60}", at in 0usize..60) {
        let m = model(&text);
        let navigation = Navigation {
            model: &m,
            registry: &REGISTRY,
            path: None,
            workspace: None,
        };
        let at = at.min(text.len());
        std::hint::black_box((navigation.signature_at(TextSize::try_from(at).unwrap()),));
    }
}

#[test]
fn a_braced_argument_of_a_proc_shows_the_procs_signature() {
    rows(&[
        ("proc f {a b} {}\nf {x §y}\n", "f [a] b"),
        ("proc f {a b} {}\nf {a §", "f [a] b"),
    ]);
}
