//! The file model: commands, targets, scopes, procs and classes.

mod common;

use std::thread;

use common::{REGISTRY, TCL_SOURCE, commands, model, scopes, token_soup};
use plume_analysis::{Target, analyze, parse_source};
use proptest::prelude::*;

#[track_caller]
fn check_commands(src: &str, expected: &[&str]) {
    assert_eq!(commands(src), expected, "src: {src:?}");
}

#[track_caller]
fn check_scopes(src: &str, expected: &[&str]) {
    assert_eq!(scopes(src), expected, "src: {src:?}");
}

#[test]
fn commands_table() {
    check_commands(
        "proc p {} {if {1} {puts a}}\np",
        &[
            "proc sig s0 ::",
            "if sig s1 :: cond",
            "puts sig s1 :: cond",
            "p proc ::p s0 ::",
        ],
    );
    check_commands(
        "namespace eval ns {proc q {} {}; q}\nq\nns::q",
        &[
            "namespace sig s0 ::",
            "proc sig s1 ::ns",
            "q proc ::ns::q s1 ::ns",
            "q unknown s0 ::",
            "ns::q proc ::ns::q s0 ::",
        ],
    );
    check_commands(
        "$cmd a\nfoo b\nset x [bar]",
        &[
            "$ dynamic s0 ::",
            "foo unknown s0 ::",
            "set sig s0 ::",
            "bar unknown s0 ::",
        ],
    );
    check_commands(
        "proc ::try {a} {}\ntry {x}",
        &["proc sig s0 ::", "try proc ::try s0 ::"],
    );
    check_commands(
        "namespace eval cfg {proc set {k v} {}}\nset a 1",
        &[
            "namespace sig s0 ::",
            "proc sig s1 ::cfg",
            "set unknown s0 ::",
        ],
    );
}

#[test]
fn commands_edge_cases() {
    // A call before the definition resolves.
    check_commands("p\nproc p {} {}", &["p proc ::p s0 ::", "proc sig s0 ::"]);
    // An expanded command word is dynamic.
    check_commands("{*}$cmd a", &["$ dynamic s0 ::"]);
    // A global script runs in scope 0 and the global namespace.
    check_commands(
        "namespace eval ns {proc q {} {after 10 {set z 1}}}",
        &[
            "namespace sig s0 ::",
            "proc sig s1 ::ns",
            "after sig s2 ::ns cond",
            "set sig s0 :: cond",
        ],
    );
    // Definition commands are in the enclosing scope and bind in the TclOO
    // dialect; method bodies have no namespace plume can know.
    check_commands(
        "oo::class create C {method m {} {puts x}}",
        &[
            "oo::class sig s0 ::",
            "method sig s0 :: cond",
            "puts sig s1  cond",
        ],
    );
    // An unknown definition command binds nothing.
    check_commands(
        "oo::define C {bogus 1}",
        &["oo::define sig s0 ::", "bogus unknown s0 :: cond"],
    );
    // Commands in substitutions inside expressions may not run.
    check_commands(
        "expr {$a && [foo]}",
        &["expr sig s0 ::", "foo unknown s0 :: cond"],
    );
    // Switch arms and lambda bodies.
    check_commands(
        "switch $x {a {foo}}\napply {{} {bar}}",
        &[
            "switch sig s0 ::",
            "foo unknown s0 :: cond",
            "apply sig s0 ::",
            "bar unknown s1 :: cond",
        ],
    );
    // A non-literal namespace name gives an unknown namespace.
    check_commands(
        "namespace eval $n {foo}",
        &["namespace sig s0 ::", "foo unknown s1 "],
    );
    check_commands(
        "namespace eval a {namespace eval b {foo}}",
        &[
            "namespace sig s0 ::",
            "namespace sig s1 ::a",
            "foo unknown s2 ::a::b",
        ],
    );
}

#[test]
fn scopes_table() {
    check_scopes("proc p {a {b 1}} {}", &["0 global", "1 proc ::p(a,b)"]);
    check_scopes(
        "namespace eval ns {proc q args {}}",
        &["0 global", "1 namespace ::ns", "2 proc ::ns::q(args)"],
    );
    check_scopes("apply {{x} {return $x}} 1", &["0 global", "1 lambda(x)"]);
    check_scopes(
        "proc p {} {uplevel 1 {set y 1}}",
        &["0 global", "1 proc ::p()", "2 opaque"],
    );
    check_scopes("after 10 {set z 1}", &["0 global"]);
    check_scopes(
        "oo::class create C {\n    variable v\n    constructor {a} {}\n    method m {b} {}\n    destructor {}\n}",
        &["0 global", "1 method C(a)", "2 method C(b)", "3 method C()"],
    );
    check_scopes(
        "oo::define D method m {x} {}",
        &["0 global", "1 method D(x) cd"],
    );
    check_scopes(
        "oo::objdefine o method m {} {}",
        &["0 global", "1 method ?() dw dr"],
    );
    check_scopes(
        "tcl::OptProc p {{-x}} {return}",
        &["0 global", "1 lambda(?) dw dr"],
    );
    check_scopes("proc p {{a b c}} {}", &["0 global", "1 proc ::p(?) dw dr"]);
}

#[test]
fn scopes_edge_cases() {
    // Class-object methods (`self method`) belong to no class.
    check_scopes(
        "oo::class create C {self method m {} {}}",
        &["0 global", "1 method ?() dw dr"],
    );
    check_scopes(
        "oo::define C self method m {} {}",
        &["0 global", "1 method ?() dw dr"],
    );
    check_scopes(
        "oo::define C {self {method m {} {}}}",
        &["0 global", "1 method ?() dw dr"],
    );
    // A class name is stripped of its leading `::`; the definition
    // command may be abbreviated.
    check_scopes(
        "oo::define ::E meth m {} {}",
        &["0 global", "1 method E() cd"],
    );
    check_scopes(
        "oo::define E destructor {}",
        &["0 global", "1 method E() cd"],
    );
    // A non-literal param list is unknown.
    check_scopes("proc p $a {}", &["0 global", "1 proc ::p(?) dw dr"]);
    // Bare and quoted param lists.
    check_scopes("proc p \"a b\" {}", &["0 global", "1 proc ::p(a,b)"]);
    // A lambda with a bare param.
    check_scopes("apply {x {return $x}} 1", &["0 global", "1 lambda(x)"]);
    // A proc defined in a method has an unknown namespace.
    check_scopes(
        "oo::class create C {method m {} {proc q {} {}}}",
        &["0 global", "1 method C()", "2 proc ?()"],
    );
    // A body that isn't braced makes no scope.
    check_scopes("proc p {} \"puts x\"", &["0 global"]);
    // Nested scripts in substitutions stay in their scope.
    check_scopes("set x [proc p {} {}]", &["0 global", "1 proc ::p()"]);
    // A call of the file's `::a::oo::define` that the parser read as the
    // bundled `oo::define` (the shadow sets hold no relative names): the
    // scopes inside it run somewhere plume can't see.
    let src = "proc ::a::oo::define {x y} {}\nnamespace eval a {oo::define C {method m {} {}}}";
    check_scopes(
        src,
        &[
            "0 global",
            "1 proc ::a::oo::define(x,y)",
            "2 namespace ::a",
            "3 opaque",
        ],
    );
    check_commands(
        src,
        &[
            "proc sig s0 ::",
            "namespace sig s0 ::",
            "oo::define proc ::a::oo::define s2 ::a",
            "method unknown s2 ::a cond",
        ],
    );
    // Commands in its script words are data passed to the proc; commands
    // in its substitutions still run.
    check_commands(
        "proc ::a::oo::define {x y} {}\nnamespace eval a {oo::define [list C] {method m {} {set x [puts]}}}",
        &[
            "proc sig s0 ::",
            "namespace sig s0 ::",
            "oo::define proc ::a::oo::define s2 ::a",
            "list sig s2 ::a",
            "method unknown s2 ::a cond",
            "set unknown s3  cond",
            "puts unknown s3  cond",
        ],
    );
    let m = model(src);
    assert!(
        m.commands
            .iter()
            .all(|c| c.binding.is_some() == (c.target == Target::Signature))
    );
}

#[test]
fn unknown_namespace_resolution() {
    // A relative call in a namespace plume can't know resolves only when
    // every proc of that name is the global one.
    check_commands(
        "proc helper {a} {}\nnamespace eval $ns {proc helper {a b} {}; helper 1 2}",
        &[
            "proc sig s0 ::",
            "namespace sig s0 ::",
            "proc sig s2 ",
            "helper unknown s2 ",
        ],
    );
    check_commands(
        "proc helper {a} {}\noo::class create C {method m {} {helper 1}}",
        &[
            "proc sig s0 ::",
            "oo::class sig s0 ::",
            "method sig s0 :: cond",
            "helper proc ::helper s2  cond",
        ],
    );
    check_commands(
        "proc helper {a} {}\nnamespace eval ns {proc helper {} {}}\noo::class create C {method m {} {helper 1}}",
        &[
            "proc sig s0 ::",
            "namespace sig s0 ::",
            "proc sig s2 ::ns",
            "oo::class sig s0 ::",
            "method sig s0 :: cond",
            "helper unknown s4  cond",
        ],
    );
}

#[test]
fn lambda_namespaces() {
    check_commands(
        "namespace eval n {apply {{} {a}}; apply {{} {b} q}; apply {{} {c} ::r::}}\napply [list {} d $x]\napply \"{} {e} $x\"",
        &[
            "namespace sig s0 ::",
            "apply sig s1 ::n",
            "a unknown s2 :: cond",
            "apply sig s1 ::n",
            "b unknown s3 ::q cond",
            "apply sig s1 ::n",
            "c unknown s4 ::r cond",
            "apply sig s0 ::",
            "list sig s0 ::",
            "apply sig s0 ::",
        ],
    );
    // A braced lambda is a literal list: `$x` names a namespace.
    check_commands(
        "apply {{} {f} $x}",
        &["apply sig s0 ::", "f unknown s1 ::$x cond"],
    );
}

#[test]
fn proc_defs() {
    let m = model("proc p {a {b 1}} {}\nproc $n {} {}\nproc q {x} \"\"");
    assert_eq!(m.procs.len(), 3);
    assert_eq!(m.procs[0].name.as_deref(), Some("p"));
    assert_eq!(m.procs[0].qualified.as_deref(), Some("::p"));
    assert_eq!(m.procs[0].command, 0);
    assert_eq!(m.procs[0].scope, Some(1));
    let params = m.procs[0].params.as_ref().unwrap();
    assert_eq!(params[0].name, "a");
    assert_eq!(params[0].default, None);
    assert_eq!(params[1].name, "b");
    assert_eq!(params[1].default.as_deref(), Some("1"));
    // Each param's range is its name.
    assert_eq!(u32::from(params[0].range.start()), 8);
    assert_eq!(u32::from(params[0].range.end()), 9);
    assert_eq!(u32::from(params[1].range.start()), 11);
    assert_eq!(u32::from(params[1].range.end()), 12);
    assert_eq!(m.procs[1].name, None);
    assert_eq!(m.procs[1].qualified, None);
    assert_eq!(m.procs[2].scope, None);
    assert_eq!(m.scopes[1].params.as_ref().unwrap().len(), 2);
}

#[test]
fn classes() {
    assert_eq!(
        common::classes(
            "oo::class create C {\n    variable v\n    constructor {a} {list $a}\n    method m {b} {}\n    destructor {}\n}"
        ),
        ["C created vars=v ctor(a) m(b)+"]
    );
    assert_eq!(
        common::classes("oo::define D {variable a}\noo::define D variable b"),
        ["D vars=a,b"]
    );
}

#[test]
fn classes_are_qualified() {
    let src = "namespace eval ns {oo::class create C {method m {} {puts $v}}}\noo::define ns::C variable v";
    assert_eq!(common::classes(src), ["ns::C created vars=v m()+"]);
    check_scopes(src, &["0 global", "1 namespace ::ns", "2 method ns::C()"]);
    // In a namespace plume can't know, a relative class name is no class.
    let src = "namespace eval $n {oo::class create C {method m {} {}}}\noo::class create C";
    assert_eq!(common::classes(src), ["C created"]);
    check_scopes(src, &["0 global", "1 namespace ", "2 method ?() dw dr"]);
    check_scopes(
        "namespace eval $n {oo::class create ::D {method m {} {}}}",
        &["0 global", "1 namespace ", "2 method D()"],
    );
}

#[test]
fn classes_edge_cases() {
    // A slot operation isn't a variable; object variables aren't the
    // class's; a later `create` marks the class created.
    assert_eq!(
        common::classes(
            "oo::define ::D {variable -append a; self variable o}\noo::define D self variable p\noo::class create D"
        ),
        ["D created vars=a"]
    );
    // An object's variables belong to no class.
    assert_eq!(model("oo::objdefine o {variable x}").classes, []);
}

#[test]
fn classes_with_dynamic_variables() {
    let dynamic = |src: &str| -> Vec<(String, bool)> {
        model(src)
            .classes
            .into_iter()
            .map(|c| (c.name, c.dynamic.variables))
            .collect()
    };
    for src in [
        // A `variable` definition word that isn't literal or is expanded.
        "oo::class create C {variable $v}",
        "oo::class create C {variable {*}$vs}",
        "oo::define C variable $v",
        "oo::define C variable {*}$vs",
        // A definition script or create body plume can't read.
        "oo::class create C $defs",
        "oo::define C $script",
        "oo::define C [list variable x]",
        "oo::define C \"variable x\"",
        // A definition command whose binding isn't complete, or that plume
        // can't name.
        "oo::define C {*}$defs",
        "oo::class create C {method {*}$m}",
        "oo::class create C {$cmd x}",
    ] {
        assert_eq!(dynamic(src), [("C".to_owned(), true)], "src: {src:?}");
    }
    for src in [
        "oo::class create C {variable a b; method m {} {}}",
        "oo::define C variable a",
        "oo::define C {variable -append a}",
    ] {
        assert_eq!(dynamic(src), [("C".to_owned(), false)], "src: {src:?}");
    }
}

#[test]
fn chains() {
    let m = model("proc p {} {if {1} {set x [foo]}}\nwhile 1 {bar}");
    let chains: Vec<Vec<usize>> = m.commands.iter().map(|c| c.chain.clone()).collect();
    assert_eq!(
        chains,
        [
            vec![0],
            vec![1],
            vec![1, 2],
            vec![1, 2, 3],
            vec![4],
            vec![4, 5],
        ]
    );
}

#[test]
fn command_at_finds_each_command() {
    let m = model("proc p {} {if {1} {set x [foo]}}\nwhile 1 {bar}");
    for (id, c) in m.commands.iter().enumerate() {
        assert_eq!(m.command_at(&c.node), Some(id));
    }
    assert_eq!(m.command_at(&m.scopes[0].body), None);
}

#[test]
fn is_proc_like() {
    let m = model("namespace eval n {proc p {} {uplevel {apply {{} {}}}}}");
    let flags: Vec<bool> = (0..m.scopes.len()).map(|s| m.is_proc_like(s)).collect();
    assert_eq!(flags, [false, false, true, false, true]);
}

#[test]
fn resolve_proc_rules() {
    let m = model("proc p {a} {}\nproc ::p {a} {}\nproc q {a} {}\nproc q {b} {}");
    assert_eq!(m.resolve_proc("::", "p"), Some(0));
    assert_eq!(m.resolve_proc("::ns", "p"), Some(0));
    assert_eq!(m.resolve_proc("::", "::p"), Some(0));
    assert_eq!(m.resolve_proc("::", "q"), None);
    assert_eq!(m.resolve_proc("::", "r"), None);
    // The namespace's own proc wins over the global one.
    let m = model("proc p {} {}\nnamespace eval ns {proc p {x} {}}");
    assert_eq!(m.resolve_proc("::ns", "p"), Some(1));
    assert_eq!(m.resolve_proc("::", "p"), Some(0));
    assert_eq!(m.resolve_proc("::", "ns::p"), Some(1));
}

/// The deepest nestings the parser accepts analyze without overflowing the
/// default 2 MiB thread stack (the inputs of plume-fmt's
/// `deep_nesting_formats`).
#[test]
fn deep_nesting_analyzes() {
    let inputs = [
        format!("set x {}a{}", "[list ".repeat(250), "]".repeat(250)),
        format!("set x [expr {{{}1}}]", "1 + ".repeat(200)),
        format!("{}{}", "if 1 {".repeat(250), "}".repeat(250)),
    ];
    for input in inputs {
        thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || {
                let parsed = parse_source(&input, &REGISTRY);
                let m = analyze(&parsed, &REGISTRY);
                assert!(!m.commands.is_empty());
            })
            .expect("thread spawns")
            .join()
            .expect("analysis did not panic or overflow");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Analysis never panics on arbitrary source, plain or wrapped in a
    /// proc, a namespace or a class definition.
    #[test]
    fn analysis_never_panics(s in TCL_SOURCE) {
        analyze_wrapped(&s);
    }

    /// The same over sequences of the words the analysis reads specially.
    #[test]
    fn analysis_never_panics_on_token_soup(s in token_soup()) {
        analyze_wrapped(&s);
    }
}

/// Analyze `s` as it is, and as a proc, a namespace and a method body.
fn analyze_wrapped(s: &str) {
    for src in [
        s.to_owned(),
        format!("proc p {{a}} {{{s}}}"),
        format!("namespace eval n {{{s}}}"),
        format!("oo::class create C {{method m {{}} {{{s}}}}}"),
    ] {
        let parsed = parse_source(&src, &REGISTRY);
        let _ = analyze(&parsed, &REGISTRY);
    }
}

#[test]
fn exclusive_branches() {
    // Whether the events of `a` (in source order) can't run in one pass,
    // leaving out the write an `if` or `switch` whose every branch writes
    // `a` makes at its end.
    let pairs = |src: &str| {
        let m = model(src);
        let a: Vec<_> = m
            .events
            .iter()
            .filter(|e| e.name == "a" && !e.range.is_empty())
            .collect();
        let mut out = Vec::new();
        for (i, x) in a.iter().enumerate() {
            for y in &a[i + 1..] {
                out.push(m.exclusive(x, y));
            }
        }
        out
    };
    // `if` bodies, and a later condition with an earlier body (tcltest's
    // `Usage`: `type($opt)` in one branch, `set type` in the other).
    assert_eq!(pairs("if {$c} {set a(1) 1} else {set a 2}"), [true]);
    assert_eq!(
        pairs("if {$c} {set a 1} elseif {$a(x)} {set a(y) 1}"),
        [true, true, false]
    );
    assert_eq!(pairs("if {$a} {set a 1}"), [false]);
    assert_eq!(pairs("if {$c} {set a 1}; set a 2"), [false]);
    assert_eq!(pairs("if {$c} {set a 1; set a 2}"), [false]);
    // Nested: the innermost command they share decides.
    assert_eq!(pairs("if {$c} {if {$d} {set a 1} else {set a 2}}"), [true]);
    assert_eq!(
        pairs("foreach x $l {if {$c} {set a 1} else {set a 2}}"),
        [true]
    );
    // `switch` arms, in one word or several.
    assert_eq!(pairs("switch $k {x {set a 1} y - z {set a 2}}"), [true]);
    assert_eq!(pairs("switch -- $k x {set a 1} y {set a 2}"), [true]);
    assert_eq!(pairs("switch $a {x {set a 1}}"), [false]);
    // Other commands' scripts all may run.
    assert_eq!(pairs("while 1 {set a 1; catch {set a 2}}"), [false]);
    // The write at the end of an `if` whose branches all write runs after
    // either branch.
    let m = model("if {$c} {set a(1) 1} else {set a 2}");
    let (end, branches): (Vec<_>, Vec<_>) = m.events.iter().partition(|e| e.range.is_empty());
    assert_eq!(end.len(), 1);
    assert!(branches.iter().all(|b| !m.exclusive(end[0], b)));
}
