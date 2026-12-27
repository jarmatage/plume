//! Static values of path words: what a word stands for when only the script
//! path and a few known variables are needed to read it.
//!
//! Every row was checked against tclsh 8.6.14.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{REGISTRY, TCL_SOURCE};
use plume_analysis::testing::{StaticEnv, list_join, static_value};
use plume_analysis::{normalize_path, parse_source};
use plume_syntax::command_words;
use proptest::prelude::*;

/// The static value of the word `word_src`, read as the second argument of
/// `set x WORD`, with `info script` equal to `script` and the variables
/// `vars` known.
fn value(word_src: &str, script: Option<&str>, vars: &[(&str, &str)]) -> Option<String> {
    let vars = table(vars);
    let env = StaticEnv {
        script,
        vars: &vars,
        env: &BTreeMap::new(),
        global: true,
    };
    value_in(word_src, &env)
}

fn table(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// The static value of the word `word_src` where `env` is known.
fn value_in(word_src: &str, env: &StaticEnv) -> Option<String> {
    let src = format!("set x {word_src}");
    let parsed = parse_source(&src, &REGISTRY);
    let root = parsed.parse.syntax_node();
    let command = root
        .children()
        .next()
        .expect("`set x WORD` parses as a command");
    let words = command_words(&command);
    assert_eq!(words.len(), 3, "word_src: {word_src:?}");
    static_value(&words[2], env)
}

#[track_caller]
fn check(word_src: &str, expected: &str) {
    let got = value(word_src, Some("/r/pkg/main.tcl"), &[("dir", "/r/p")]);
    assert_eq!(got.as_deref(), Some(expected), "word: {word_src:?}");
}

#[track_caller]
fn check_none(word_src: &str) {
    let got = value(word_src, Some("/r/pkg/main.tcl"), &[("dir", "/r/p")]);
    assert_eq!(got, None, "word: {word_src:?}");
}

#[test]
fn plan_rows() {
    check(
        "[file join [file dirname [info script]] lib a.tcl]",
        "/r/pkg/lib/a.tcl",
    );
    check("[file join $dir a.tcl]", "/r/p/a.tcl");
    check("$dir/sub/a.tcl", "/r/p/sub/a.tcl");
    check(r#""[file join $dir a.tcl]""#, "/r/p/a.tcl");
    check(
        "[file normalize [file join [file dirname [info script]] .. x.tcl]]",
        "/r/x.tcl",
    );
    check("[file join /a /b c]", "/b/c");
    check("[file dirname a.tcl]", ".");
    check("[file dirname /a]", "/");
    check("[file dirname /a/b/]", "/a");
    check("{a b}", "a b");
    check(
        r#"[list source [file join $dir "a b.tcl"]]"#,
        "source {/r/p/a b.tcl}",
    );
    check(r#"[list a {} "x{y" "a\\"]"#, r"a {} x\{y a\\");
}

#[test]
fn plan_none_rows() {
    check_none("$x");
    check_none("[pwd]");
    check_none("[file join $dir {*}$l]");
    check_none("[info script x]");
    check_none("[file normalize rel.tcl]");
    check_none("$dir(x)");
    assert_eq!(value("[info script]", None, &[]), None);
}

#[test]
fn words_and_substitutions() {
    check("a.tcl", "a.tcl");
    check(r"a\tb", "a\tb");
    check(r#""a\tb""#, "a\tb");
    check("{$dir [x]}", "$dir [x]");
    check("${dir}/x", "/r/p/x");
    check(r#""$dir/x y""#, "/r/p/x y");
    check("[info script]", "/r/pkg/main.tcl");
    check("[file join [info script] x]", "/r/pkg/main.tcl/x");
    check("[ file join $dir a ]", "/r/p/a");
    check("[{file} join a]", "a");
    check("${dir}(x)", "/r/p(x)");
    check("[file join $dir a;]", "/r/p/a");
    // Expansion, other braces and malformed words have no static value.
    check_none("{*}$dir");
    check_none("{*}{a b}");
    check_none("[file join $dir a]x[y]");
    check_none("$dir[pwd]");
    check_none("$nope");
    check_none("$::dir");
}

#[test]
fn command_substitutions_must_be_one_static_command() {
    check_none("[]");
    check_none("[ ]");
    check_none("[file join a; file join b]");
    check_none("[file join a\n file join b]");
    check_none("[# c\nfile join a]");
    check_none("[$cmd a]");
    check_none("[::file join a]");
    check_none("[file]");
    check_none("[file nope a]");
    check_none("[file join]");
    check_none("[info]");
    check_none("[info level]");
    check_none("[file join [pwd] a]");
    check_none("[file join [file join [pwd]] a]");
    check_none("[list [pwd]]");
    check_none("[file join a [");
    check_none(r#""[file join a""#);
    check_none("{*}[file join a]");
}

/// The nesting plume reads is bounded, well below what tclsh evaluates.
#[test]
fn nesting_is_bounded() {
    let nested = |depth: usize| {
        let word = format!("{}a{}", "[file join ".repeat(depth), "]".repeat(depth));
        value(&word, None, &[])
    };
    assert_eq!(nested(1).as_deref(), Some("a"));
    assert_eq!(nested(32).as_deref(), Some("a"));
    assert_eq!(nested(33), None);
    // Substitutions side by side don't add up.
    let word = "[file join a]".repeat(40);
    assert_eq!(value(&word, None, &[]), Some("a".repeat(40)));
}

#[test]
fn file_join_follows_tcl() {
    check("[file join a b]", "a/b");
    check("[file join a]", "a");
    check(r#"[file join ""]"#, "");
    check(r#"[file join "" a]"#, "a");
    check(r#"[file join a ""]"#, "a");
    check("[file join a/ b]", "a/b");
    check("[file join a// //b]", "/b");
    check("[file join a //b]", "/b");
    check("[file join a /]", "/");
    check("[file join / a]", "/a");
    check("[file join // a]", "/a");
    check("[file join a/ /b]", "/b");
    check("[file join a ./b]", "a/./b");
    check("[file join a ../b]", "a/../b");
    check("[file join /a/ b/]", "/a/b");
    check("[file join a//b c]", "a/b/c");
    check("[file join a b//]", "a/b");
    check("[file join /a//b]", "/a/b");
    check("[file join . a]", "./a");
    check(r#"[file join "a b" c]"#, "a b/c");
    check("[file join a//~b]", "a/~b");
    // A tilde at the start of a part means a home directory to Tcl.
    check_none("[file join a ~b]");
    check_none("[file join ~a b]");
    check_none("[file join ~]");
}

#[test]
fn file_dirname_follows_tcl() {
    check("[file dirname /]", "/");
    check("[file dirname //a]", "/");
    check(r#"[file dirname ""]"#, ".");
    check("[file dirname a//b]", "a");
    check("[file dirname /a//b]", "/a");
    check("[file dirname a/b/c]", "a/b");
    check("[file dirname a//b/c]", "a/b");
    check("[file dirname //a//b/c]", "/a/b");
    check("[file dirname ./a]", ".");
    check("[file dirname ../a]", "..");
    check("[file dirname a/]", ".");
    check("[file dirname [file dirname /a]]", "/");
    check_none("[file dirname ~]");
    check_none("[file dirname ~/a]");
    check_none("[file dirname a b]");
    check_none("[file dirname]");
}

#[test]
fn file_normalize_follows_tcl() {
    check("[file normalize /a/./b/../c]", "/a/c");
    check("[file normalize /../a]", "/a");
    check("[file normalize /]", "/");
    check("[file normalize /a/]", "/a");
    check("[file normalize //a//b]", "/a/b");
    check("[file normalize /a/b/..]", "/a");
    check("[file normalize /a/b/../../..]", "/");
    check("[file normalize /a/...]", "/a/...");
    check_none("[file normalize]");
    check_none("[file normalize ~]");
    check_none("[file normalize a b]");
    check_none("[file normalize]");
}

#[test]
fn list_follows_tcl() {
    check("[list]", "");
    check("[list a]", "a");
    check(r#"[list "a b" c]"#, "{a b} c");
    check("[list [info script] {}]", "/r/pkg/main.tcl {}");
    check("[list [list a b] c]", "{a b} c");
}

#[test]
fn info_script_needs_a_script() {
    let vars = [];
    assert_eq!(value("[info script]", None, &vars), None);
    assert_eq!(value("[file dirname [info script]]", None, &vars), None);
    assert_eq!(
        value("[info script]", Some("/a/b.tcl"), &vars).as_deref(),
        Some("/a/b.tcl")
    );
    // An unrelated word still has a value without a script.
    assert_eq!(value("a/b", None, &vars).as_deref(), Some("a/b"));
}

#[test]
fn list_join_follows_tcl_merge() {
    let join = |elements: &[&str]| {
        let owned: Vec<String> = elements.iter().map(|s| (*s).to_owned()).collect();
        list_join(&owned)
    };
    assert_eq!(join(&[]), "");
    assert_eq!(join(&[""]), "{}");
    assert_eq!(join(&["a", "", "b"]), "a {} b");
    // Whitespace and `[ $ ; \` brace the element when that is safe.
    for (element, expected) in [
        ("a b", "{a b}"),
        ("a\nb", "{a\nb}"),
        ("a\tb", "{a\tb}"),
        ("a\x0bb", "{a\x0bb}"),
        ("a;b", "{a;b}"),
        ("a$b", "{a$b}"),
        ("a[b", "{a[b}"),
        (r"a\b", r"{a\b}"),
        (r#"a b"c"#, r#"{a b"c}"#),
        ("a{b}c d", "{a{b}c d}"),
        (r"a\{ b", r"{a\{ b}"),
        (r"a b\\", r"{a b\\}"),
        (" ", "{ }"),
        ("é b", "{é b}"),
        ("\u{a0}x", "\u{a0}x"),
        // Balanced braces alone don't brace an element, but a leading one
        // does; `]` and `"` are escaped on their own.
        ("a{b}", "a{b}"),
        ("{a}", "{{a}}"),
        ("{}", "{{}}"),
        ("{a}]", "{{a}]}"),
        ("a]b", r"a\]b"),
        ("]", r"\]"),
        (r#"a"b"#, r#"a\"b"#),
        (r#"a"{b}"#, r#"a\"{b}"#),
        ("a]b{c}", r"a\]b{c}"),
        (r#"""#, r#"{"}"#),
        (r#""q""#, r#"{"q"}"#),
        (r#"\""#, r#"{\"}"#),
        (r"\{]", r"{\{]}"),
        ("#", "{#}"),
        ("~a", "~a"),
        ("a#", "a#"),
        ("plain", "plain"),
    ] {
        assert_eq!(join(&[element]), expected, "element: {element:?}");
    }
    // Unbalanced braces, or a final backslash, force escapes.
    for (element, expected) in [
        ("x{y", r"x\{y"),
        ("{a}\\", r"\{a\}\\"),
        ("}{]", r"\}\{\]"),
        ("{a]", r"\{a\]"),
        ("{", r"\{"),
        ("}", r"\}"),
        ("a}", r"a\}"),
        ("a}b{", r"a\}b\{"),
        ("a {b", r"a\ \{b"),
        ("a b}", r"a\ b\}"),
        ("{a b", r"\{a\ b"),
        ("a{ b", r"a\{\ b"),
        (r"a\", r"a\\"),
        (r"a b\", r"a\ b\\"),
        (r"\", r"\\"),
        ("a\\\nb", "a\\\\\\nb"),
        ("a \\\nb", "a\\ \\\\\\nb"),
        (r"a {b\}", r"a\ \{b\\\}"),
        ("a\nb{", r"a\nb\{"),
        ("a\tb}", r"a\tb\}"),
        ("a\rb{", r"a\rb\{"),
        ("a\x0cb{", r"a\fb\{"),
        ("a\x0bb{", r"a\vb\{"),
        ("a$b{", r"a\$b\{"),
        ("a;b{", r"a\;b\{"),
        ("a[b{", r"a\[b\{"),
    ] {
        assert_eq!(join(&[element]), expected, "element: {element:?}");
    }
    // A `#` quotes the first element only.
    assert_eq!(join(&["#a{", "b"]), r"\#a\{ b");
    assert_eq!(join(&["#a", "#b"]), "{#a} #b");
    assert_eq!(join(&["x", "#a"]), "x #a");
}

#[test]
fn list_join_round_trips_through_split_list() {
    let elements: Vec<String> = [
        "", "a", "a b", "x{y", "a\\", "{", "}", "a}b{", "$x", "[y]", "a;b", "\"q\"", "a\nb",
        "a\\\nb", "#a", "{}", "é",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let joined = list_join(&elements);
    assert_eq!(plume_syntax::split_list(&joined), Some(elements));
}

#[test]
fn normalize_path_is_lexical() {
    let norm = |p: &str| normalize_path(Path::new(p));
    assert_eq!(norm("/a/./b/../c"), Path::new("/a/c"));
    assert_eq!(norm("/../a"), Path::new("/a"));
    assert_eq!(norm("a/../../b"), Path::new("../b"));
    assert_eq!(norm("/"), Path::new("/"));
    assert_eq!(norm("/.."), Path::new("/"));
    assert_eq!(norm("//a//b/"), Path::new("/a/b"));
    assert_eq!(norm("./a"), Path::new("a"));
    assert_eq!(norm("a/b/.."), Path::new("a"));
    assert_eq!(norm("../../a"), Path::new("../../a"));
    assert_eq!(norm("a/.."), Path::new("."));
    assert_eq!(norm(""), Path::new("."));
}

/// `$::env(NAME)` has the value the project promises.
#[test]
fn environment_variables() {
    let promised = table(&[("DIR", "/w/scripts"), ("LIB", "lib"), ("a b", "x")]);
    let vars = table(&[("n", "LIB")]);
    let at = |word: &str, global: bool| {
        let env = StaticEnv {
            script: None,
            vars: &vars,
            env: &promised,
            global,
        };
        value_in(word, &env)
    };
    for (word, expected) in [
        ("$::env(DIR)/lib.tcl", "/w/scripts/lib.tcl"),
        ("${::env(DIR)}/lib.tcl", "/w/scripts/lib.tcl"),
        ("\"$::env(DIR)/$::env(LIB).tcl\"", "/w/scripts/lib.tcl"),
        ("[file join $::env(DIR) $::env(LIB)]", "/w/scripts/lib"),
        ("$::env(a b)", "x"),
    ] {
        assert_eq!(at(word, true).as_deref(), Some(expected), "{word}");
        assert_eq!(at(word, false).as_deref(), Some(expected), "{word}");
    }
    // `$env` is another variable outside the global scope.
    for word in ["$env(DIR)", "${env(DIR)}"] {
        assert_eq!(at(word, true).as_deref(), Some("/w/scripts"), "{word}");
        assert_eq!(at(word, false), None, "{word}");
    }
    for word in [
        "$::env(OTHER)",
        "$::env($n)",
        "$::env",
        "$::other(DIR)",
        "$ns::env(DIR)",
        "$::env(DIR",
        "$::env()",
    ] {
        assert_eq!(at(word, true), None, "{word}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// No source makes `static_value` panic, however its parts nest.
    #[test]
    fn static_value_never_panics(s in TCL_SOURCE) {
        let vars: BTreeMap<String, String> =
            [("dir".to_owned(), "/r/p".to_owned())].into_iter().collect();
        let env = StaticEnv { script: Some("/r/pkg/main.tcl"), vars: &vars, env: &vars, global: true };
        let src = format!("set x [file join $dir {s}]");
        let parsed = parse_source(&src, &REGISTRY);
        let root = parsed.parse.syntax_node();
        for node in root.descendants() {
            if matches!(
                node.kind(),
                plume_syntax::SyntaxKind::BARE_WORD
                    | plume_syntax::SyntaxKind::BRACED_WORD
                    | plume_syntax::SyntaxKind::QUOTED_WORD
            ) {
                let _ = static_value(&node, &env);
            }
        }
    }

    /// `list_join` output always splits back into its elements.
    #[test]
    fn list_join_round_trips(elements in proptest::collection::vec(".{0,12}", 0..5)) {
        let joined = list_join(&elements);
        prop_assert_eq!(plume_syntax::split_list(&joined), Some(elements));
    }

    /// Normalizing twice changes nothing.
    #[test]
    fn normalize_path_is_idempotent(p in "[a-z./]{0,20}") {
        let once = normalize_path(Path::new(&p));
        prop_assert_eq!(normalize_path(&once), once);
    }
}
