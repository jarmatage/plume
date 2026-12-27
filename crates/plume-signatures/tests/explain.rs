//! Error messages, abbreviations and command paths of bound calls.

mod common;

use common::shapes;
use plume_signatures::Registry;
use plume_syntax::Dialect;

const EXTRA: &str = r#"
[[command]]
name = "t-syn"
synopsis = "t-syn a ?b?"
args = [{ name = "a" }, { name = "b", optional = true }]

[[command]]
name = "t-syn-ens"
[[command.subcommand]]
name = "go"
synopsis = "t-syn-ens go fast"
args = [{ name = "fast" }]

[[command]]
name = "t-mov"
options = [{ name = "-v", value = "value" }]
args = [{ name = "rest", variadic = true }]

[[command]]
name = "t-amb"
[[command.subcommand]]
name = "list"
exact = true
[[command.subcommand]]
name = "last"
[[command.subcommand]]
name = "lset"

[[command]]
name = "t-mf"
[[command.form]]
options = [{ name = "-b" }, { name = "-a" }]
args = [{ name = "x" }]
[[command.form]]
options = [{ name = "-a" }, { name = "-c" }]
args = [{ name = "x" }]

[[command]]
name = "t-mf2"
[[command.form]]
options = [{ name = "-p", required = true }]
[[command.form]]
options = [{ name = "-q", required = true }]

[[command]]
name = "t-mf3"
[[command.form]]
options = [{ name = "-all" }]
args = [{ name = "x" }]
[[command.form]]
options = [{ name = "-alpha" }]
args = [{ name = "x" }]
"#;

fn registry() -> Registry {
    let mut reg = Registry::empty();
    for (text, origin) in [
        (include_str!("data/bind.toml"), "bind.toml"),
        (include_str!("data/handlers.toml"), "handlers.toml"),
        (EXTRA, "extra.toml"),
    ] {
        reg.add_toml(text, origin).expect("valid test signatures");
    }
    reg
}

fn message(reg: &Registry, dialect: Dialect, src: &str) -> Option<String> {
    let words = shapes(src);
    let binding = reg.bind(dialect, &words)?;
    reg.error_message(dialect, &words, &binding)
}

fn abbreviations(reg: &Registry, src: &str) -> Vec<(usize, String)> {
    let words = shapes(src);
    let binding = reg.bind(Dialect::Tcl, &words).expect("a known command");
    reg.abbreviations(Dialect::Tcl, &words, &binding)
}

fn check(table: &[(&str, &str)]) {
    let reg = registry();
    for (src, expected) in table {
        assert_eq!(
            message(&reg, Dialect::Tcl, src).as_deref(),
            Some(*expected),
            "src: {src}"
        );
    }
}

/// One assertion per error row of `bind_table` (tests/bind.rs).
#[test]
fn bind_table_messages() {
    check(&[
        (r"t-pos a", r#"wrong # args for "t-pos""#),
        (r"t-pos a b c d", r#"wrong # args for "t-pos""#),
        (r"t-forms", r#"wrong # args for "t-forms""#),
        (r"t-forms a b c", r#"wrong # args for "t-forms""#),
        (
            r"t-ens l s",
            r#"ambiguous subcommand "l": could be last or length"#,
        ),
        (
            r"t-ens x",
            r#"unknown subcommand "x": must be last, length, or nested"#,
        ),
        (r"t-ens", r#"wrong # args for "t-ens""#),
        (r"t-ens length", r#"wrong # args for "t-ens length""#),
        (
            r"t-opts -al a",
            r#"ambiguous option "-al": could be -all or -alpha"#,
        ),
        (
            r"t-opts -x a b",
            r#"bad option "-x": must be -all, -alpha, -nocase, -start, or -var"#,
        ),
        (r"t-opts -start a", r#"wrong # args for "t-opts""#),
        (r"t-after n d", r#"missing required option "-must""#),
        (
            r"t-after n d -must -bogus",
            r#"bad option "-bogus": must be -body, -must, or -result"#,
        ),
        (r"t-after n d -must x", r#"wrong # args for "t-after""#),
        (r"t-after n", r#"wrong # args for "t-after""#),
        (r"t-none x", r#"wrong # args for "t-none""#),
        (
            r"t-exact -nocomp x",
            r#"bad option "-nocomp": must be -all or -nocomplain"#,
        ),
        (
            r"t-hist ad x",
            r#"unknown subcommand "ad": must be add or info"#,
        ),
    ]);
}

/// One assertion per error row of `handler_table` and
/// `handler_edge_cases` (tests/handlers.rs).
#[test]
fn handler_table_messages() {
    check(&[
        (r"if {$x} {a} elsif {$y} {b}", r#"wrong # args for "if""#),
        (r"if {$x}", r#"wrong # args for "if""#),
        (r"if {$x} {a} else", r#"wrong # args for "if""#),
        (r"if", r#"wrong # args for "if""#),
        (r"switch -bogus $x {}", r#"bad option "-bogus""#),
        (r"switch $x a {b} c", r#"wrong # args for "switch""#),
        (r"switch $x", r#"wrong # args for "switch""#),
        (r"switch -matchvar", r#"wrong # args for "switch""#),
        (r"try {a} on error {m}", r#"wrong # args for "try""#),
        (
            r"try {a} finally {d} on error {m} {b}",
            r#"wrong # args for "try""#,
        ),
        (r"try {a} catch {b}", r#"wrong # args for "try""#),
        (r"try", r#"wrong # args for "try""#),
        (r"foreach x $l y {b}", r#"wrong # args for "foreach""#),
        (r"variable", r#"wrong # args for "variable""#),
        (r"upvar 1 a", r#"wrong # args for "upvar""#),
        (r"uplevel 1", r#"wrong # args for "uplevel""#),
        (r"dict update d k {b}", r#"wrong # args for "dict update""#),
        (r"dict filter $d bogus", r#"unknown subcommand "bogus""#),
        (r"dict filter $d", r#"wrong # args for "dict filter""#),
        (
            r"dict filter $d script {k v}",
            r#"wrong # args for "dict filter""#,
        ),
        (
            r"after i",
            r#"ambiguous subcommand "i": could be idle or info"#,
        ),
        (
            r"after bogus",
            r#"bad argument "bogus": must be cancel, idle, info, or an integer"#,
        ),
        (
            r"after {}",
            r#"bad argument "": must be cancel, idle, info, or an integer"#,
        ),
        (r"after", r#"wrong # args for "after""#),
        (r"after cancel", r#"wrong # args for "after""#),
        (r"after info a b", r#"wrong # args for "after""#),
        (r"oo::define C bogus x", r#"unknown subcommand "bogus""#),
        (r"oo::define C", r#"wrong # args for "oo::define""#),
        (
            r"oo::define C method m {a}",
            r#"wrong # args for "oo::define""#,
        ),
        (r"oo::define C m x", r#"wrong # args for "oo::define""#),
        (r"oo::objdefine o", r#"wrong # args for "oo::objdefine""#),
        (
            r"namespace upvar ns a",
            r#"wrong # args for "namespace upvar""#,
        ),
        (r"namespace upvar", r#"wrong # args for "namespace upvar""#),
    ]);
}

#[test]
fn other_messages() {
    check(&[
        // A synopsis, at the innermost signature.
        (r"t-syn", r#"wrong # args: should be "t-syn a ?b?""#),
        (
            r"t-syn-ens go",
            r#"wrong # args: should be "t-syn-ens go fast""#,
        ),
        (r"t-syn-ens", r#"wrong # args for "t-syn-ens""#),
        // Exact subcommands are valid names but never "could be" candidates.
        (
            r"t-amb l",
            r#"ambiguous subcommand "l": could be last or lset"#,
        ),
        (
            r"t-amb x",
            r#"unknown subcommand "x": must be last, list, or lset"#,
        ),
        // Subcommand words are shown as written.
        (r"t-ens len", r#"wrong # args for "t-ens len""#),
        (r"t-ens nested x", r#"unknown subcommand "x": must be deep"#),
        (r"t-mov -v", r#"option "-v" needs a value"#),
        // The union of options over all forms.
        (r"t-mf -x y", r#"bad option "-x": must be -a, -b, or -c"#),
        // The first required option of the first form that has one.
        (r"t-mf2 x", r#"missing required option "-p""#),
    ]);
}

#[test]
fn oo_define_dialect_message() {
    let reg = registry();
    assert_eq!(
        message(&reg, Dialect::OoDefine, "method m {a}").as_deref(),
        Some(r#"wrong # args for "method""#)
    );
}

#[test]
fn no_message_unless_error() {
    let reg = registry();
    for src in [
        "t-pos a {b}",
        "t-ens length s",
        "t-hist",
        "t-opts $o a b",
        "t-ens $s x",
        "foreach x {*}$l {b}",
        "if {$x} {a}",
    ] {
        assert_eq!(message(&reg, Dialect::Tcl, src), None, "src: {src}");
    }
    // An unknown command has no binding at all.
    assert!(reg.bind(Dialect::Tcl, &shapes("nope a")).is_none());
}

#[test]
fn abbreviations_table() {
    let reg = registry();
    let table: &[(&str, &[(usize, &str)])] = &[
        (r"t-ens len s", &[(1, "length")]),
        (r"t-opts -no a", &[(1, "-nocase")]),
        (r"t-ens length s", &[]),
        (r"dict filter $d scr {k v} {b}", &[(3, "script")]),
        (r"dict filter $d script {k v} {b}", &[]),
        (r"dict filter $d k a b", &[(3, "key")]),
        (r"after id {a}", &[(1, "idle")]),
        (r"after idle {a}", &[]),
        (r"after 100 {a}", &[]),
        (r"switch -gl $x {}", &[(1, "-glob")]),
        (r"switch -glob $x {}", &[]),
        // An error binding reports nothing.
        (r"t-ens x", &[]),
        (r"t-ens le", &[]),
        // Exact names are never abbreviations.
        (r"t-exact -a x", &[(1, "-all")]),
        (r"t-exact -nocomplain x", &[]),
        (r"t-hist in 3", &[(1, "info")]),
        (r"t-hist add x", &[]),
        // Nested subcommands, each reported at its own word.
        (r"t-ens nes deep {b}", &[(1, "nested")]),
        (r"t-ens nes de {b}", &[(1, "nested"), (2, "deep")]),
        // Definition commands, directly and through `self`.
        (r"oo::define C meth m {a} {b}", &[(2, "method")]),
        (r"oo::define C self meth m {} {}", &[(3, "method")]),
        // Options are matched against the union over all forms.
        (r"t-mf -a x", &[]),
        (r"t-mf -b x", &[]),
        (r"t-mf3 -all x", &[]),
        (r"t-mf3 -al x", &[]),
        (r"t-mf3 -alp x", &[(1, "-alpha")]),
        // Dynamic words abstain.
        (r"t-ens $s x", &[]),
    ];
    for (src, expected) in table {
        let expected: Vec<(usize, String)> =
            expected.iter().map(|(i, n)| (*i, n.to_string())).collect();
        assert_eq!(abbreviations(&reg, src), expected, "src: {src}");
    }
}

#[test]
fn command_path_table() {
    let reg = registry();
    let table: &[(&str, &[&str])] = &[
        (r"t-pos a b", &["t-pos"]),
        (r"t-ens len s", &["t-ens", "length"]),
        (r"t-ens nes de {b}", &["t-ens", "nested", "deep"]),
        // A dynamic binding keeps the subcommands it reached.
        (r"t-ens $s x", &["t-ens"]),
        // An error binding stops at the word that isn't a subcommand.
        (r"t-ens x", &["t-ens"]),
        (r"after id {a}", &["after", "idle"]),
        (r"oo::define C meth m {a} {b}", &["oo::define", "method"]),
        // A default subcommand no word names isn't in the path.
        (r"t-hist", &["t-hist"]),
    ];
    for (src, expected) in table {
        let words = shapes(src);
        let binding = reg.bind(Dialect::Tcl, &words).expect("a known command");
        assert_eq!(
            reg.command_path(Dialect::Tcl, &words, &binding),
            *expected,
            "src: {src}"
        );
    }
    let bundled = Registry::bundled();
    let words = shapes("::info ex x");
    let binding = bundled.bind(Dialect::Tcl, &words).expect("info binds");
    assert_eq!(
        bundled.command_path(Dialect::Tcl, &words, &binding),
        ["info", "exists"]
    );
}

const TCL_SOURCE: &str =
    r#"(?:[ a-z0-9A-FUxé😀$\\\[\]{}"\;#\n\r\t\x0b\x0c()*:-]|\{\*\}|\$\{){0,300}"#;

const NAMES: &[&str] = &[
    "t-pos",
    "t-ens",
    "t-opts",
    "t-after",
    "t-exact",
    "t-hist",
    "t-amb",
    "t-mf",
    "t-mf3",
    "if",
    "switch",
    "after",
    "dict filter",
    "namespace upvar",
    "oo::define",
    "oo::objdefine",
];

proptest::proptest! {
    #[test]
    fn explain_never_panics(src in TCL_SOURCE) {
        let reg = registry();
        for name in NAMES {
            let words = shapes(&format!("{name} {src}"));
            for dialect in [Dialect::Tcl, Dialect::OoDefine, Dialect::OoObjDefine] {
                if let Some(binding) = reg.bind(dialect, &words) {
                    let _ = reg.error_message(dialect, &words, &binding);
                    let _ = reg.abbreviations(dialect, &words, &binding);
                }
            }
        }
    }
}
