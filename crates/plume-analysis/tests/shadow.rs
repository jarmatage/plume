//! User procs named like bundled commands, and the helpers for command and
//! variable names.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use plume_analysis::testing::{namespace_of, shadow_by_full_walk};
use plume_analysis::{is_identifier, parse_source, qualify, var_name_parts};
use plume_signatures::Registry;
use plume_syntax::{SyntaxKind, SyntaxNode, command_words};
use proptest::prelude::*;

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(ToString::to_string).collect()
}

/// For each top-level command, whether any of its words has a `SCRIPT` child.
fn has_script(root: &SyntaxNode) -> Vec<bool> {
    root.children()
        .filter(|n| n.kind() == SyntaxKind::COMMAND)
        .map(|c| {
            command_words(&c)
                .iter()
                .any(|w| w.children().any(|n| n.kind() == SyntaxKind::SCRIPT))
        })
        .collect()
}

fn script_flags(src: &str) -> Vec<bool> {
    let registry = Registry::bundled();
    let parsed = parse_source(src, &registry);
    has_script(&parsed.parse.syntax_node())
}

#[test]
fn shadowed_body_not_parsed() {
    assert_eq!(
        script_flags("proc ::try {a} {}\ntry {set x 1}"),
        [true, false]
    );
    assert_eq!(script_flags("try {set x 1}"), [true]);
}

#[test]
fn shadow_sets() {
    let registry = Registry::bundled();
    let src = "proc ::a::b::if {} {}\nnamespace eval cfg {proc set {k v} {}}\nproc myproc {} {}";
    let parsed = parse_source(src, &registry);
    assert_eq!(parsed.shadowed.tails, set(&["if", "set"]));
    assert_eq!(parsed.shadowed.full, set(&["a::b::if"]));
}

#[test]
fn qualified_call_needs_full_name() {
    assert_eq!(
        script_flags("proc ns::class {} {}\noo::class create C {method m {} {}}"),
        [true, true]
    );
}

#[test]
fn dynamic_proc_name_ignored() {
    assert_eq!(
        script_flags("proc $n {} {}\nif {1} {set x 1}"),
        [true, true]
    );
}

#[test]
fn procs_inside_oo_define_are_not_collected() {
    let registry = Registry::bundled();
    let parsed = parse_source("oo::class create C {proc if {} {}}", &registry);
    assert!(parsed.shadowed.tails.is_empty());
}

#[test]
fn nested_proc_is_collected() {
    let registry = Registry::bundled();
    let parsed = parse_source("proc outer {} {proc while {} {}}", &registry);
    assert_eq!(parsed.shadowed.tails, set(&["while"]));
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::bundled);

/// The names a text's procs shadow, which must be those a walk of the whole
/// tree finds.
fn tails(text: &str) -> BTreeSet<String> {
    let shadowed = parse_source(text, &REGISTRY).shadowed;
    assert_eq!(shadowed, shadow_by_full_walk(text, &REGISTRY), "{text:?}");
    shadowed.tails
}

/// Each spelling of `proc` that `tclsh8.6` takes for the command.
#[test]
fn an_escaped_proc_shadows() {
    for text in [
        r"\proc if {} {}",
        r"pr\oc if {} {}",
        r"pro\c if {} {}",
        r"\x70roc if {} {}",
        r"p\x72oc if {} {}",
        r"p\162oc if {} {}",
        r"pr\157c if {} {}",
        r"pro\143 if {} {}",
        r"p\u0072oc if {} {}",
        r"p\u72oc if {} {}",
        r"p\U00000072oc if {} {}",
        r#""p\x72oc" if {} {}"#,
        r"::pr\oc if {} {}",
        "\\\n  proc if {} {}",
        "set a 1; \\\n proc \\\n if {} {}",
        r"namespace eval a {pr\oc if {} {}}",
        r"set x [pr\oc if {} {}]",
        r"proc f {} {if {1} {while 1 {p\x72oc if {} {}}}}",
    ] {
        assert_eq!(tails(text), set(&["if"]), "{text:?}");
    }
}

/// And spellings that it doesn't.
#[test]
fn a_word_that_only_looks_like_proc_shadows_nothing() {
    for text in [
        r"p\roc if {} {}",
        "pr\\\noc if {} {}",
        "\"pr\\\noc\" if {} {}",
        r"{pr\oc} if {} {}",
        r"p\x072oc if {} {}",
        r"p\0162oc if {} {}",
        "# proc if {} {}",
        "set proc {if {} {}}",
    ] {
        assert_eq!(tails(text), set(&[]), "{text:?}");
    }
}

/// Every Tcl file under `dir`.
fn tcl_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            tcl_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "tcl" || e == "tm") {
            found.push(path);
        }
    }
}

#[test]
fn the_pruned_walk_agrees_on_every_fixture() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for tests in ["plume-fmt", "plume-lint", "plume-syntax", "plume"] {
        tcl_files(&crates.join(tests).join("tests"), &mut files);
    }
    assert!(files.len() > 30, "{files:?}");
    for file in files {
        tails(&String::from_utf8_lossy(&fs::read(file).unwrap()));
    }
}

/// Pieces that make scripts, escapes that are cut short included.
const PIECES: &[&str] = &[
    "proc",
    " if ",
    "::",
    "if",
    "{} {}",
    "\n",
    ";",
    " ",
    "{",
    "}",
    "[",
    "]",
    "\"",
    "\\",
    "\\\n",
    "p",
    "r",
    "o",
    "c",
    "x70",
    "162",
    "u006f",
    "namespace eval a ",
    "oo::class create C ",
    "#",
    "$",
    "if 0 ",
    "eval ",
    "0",
    "1",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn the_pruned_walk_finds_what_the_full_one_does(
        parts in prop::collection::vec(prop::sample::select(PIECES), 0..20),
    ) {
        tails(&parts.concat());
    }

    /// A `proc` with some of its letters escaped, in scripts that are read
    /// from braces, quotes and brackets.
    #[test]
    fn the_pruned_walk_finds_an_escaped_proc(
        hows in prop::collection::vec(0..8u8, 4),
        around in prop::sample::select(&[
            ("", ""), ("if 1 {", "}"), ("if 1 \"", "\""), ("set x [", "]"), ("eval \"\\", "\""),
            ("namespace eval a {", "}"), ("proc f {} {", "}"), ("set y 1; \\\n", "\n"),
        ][..]),
    ) {
        let mut text = around.0.to_owned();
        for (c, how) in "proc".chars().zip(hows) {
            let code = u32::from(c);
            match how {
                0 => write!(text, "\\{c}"),
                1 => write!(text, "\\x{code:x}"),
                2 => write!(text, "\\{code:o}"),
                3 => write!(text, "\\u{code:04x}"),
                4 => write!(text, "\\U{code:x}"),
                _ => write!(text, "{c}"),
            }
            .unwrap();
        }
        text.push_str(" while {} {}");
        text.push_str(around.1);
        tails(&text);
    }
}

#[test]
fn names_table() {
    assert_eq!(qualify("::", "::a"), "::a");
    assert_eq!(qualify("::x", "::a"), "::a");
    assert_eq!(qualify("::", "b"), "::b");
    assert_eq!(qualify("::a", "b::c"), "::a::b::c");
    assert_eq!(namespace_of("::a::b"), "::a");
    assert_eq!(namespace_of("::b"), "::");
    assert_eq!(var_name_parts("a(x)"), Some(("a".to_string(), true)));
    assert_eq!(var_name_parts("a"), Some(("a".to_string(), false)));
    assert_eq!(var_name_parts("::x"), None);
    assert_eq!(var_name_parts("a::x"), None);
    assert_eq!(var_name_parts(""), None);
    assert_eq!(var_name_parts("(x)"), None);
    assert!(is_identifier("a_1"));
    assert!(!is_identifier("1a"));
    assert!(!is_identifier("->"));
    assert!(!is_identifier(""));
}
