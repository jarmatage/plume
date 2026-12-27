//! File contexts: the procs, classes, objects, globals and packages a file
//! sees through the workspace graph.
//!
//! Every row that depends on how Tcl resolves a name was checked against
//! tclsh 8.6.14.

mod common;

use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;

use common::{RUN, W, token_soup, ws};
use plume_analysis::{ClassView, Ctor, FileContext, Loads, Membership, Param, Resolved, Workspace};
use proptest::prelude::*;

const SOURCE: &str = "source [file join [file dirname [info script]] ";

/// `source` of `file` beside the sourcing file.
fn source(file: &str) -> String {
    format!("{SOURCE}{file}]\n")
}

fn context(w: &Workspace, file: &str) -> FileContext {
    w.context(Path::new(file))
}

/// `a,b=0` for params `a {b 0}`; `?` when unknown.
fn params(params: Option<&[Param]>) -> String {
    match params {
        None => "?".to_owned(),
        Some(params) => params
            .iter()
            .map(|p| match &p.default {
                Some(d) => format!("{}={d}", p.name),
                None => p.name.clone(),
            })
            .collect::<Vec<_>>()
            .join(","),
    }
}

/// `nothing`, `ambiguous`, or `proc(PARAMS) [PACKAGES]` with ` in-file`.
fn show(resolved: Resolved) -> String {
    match resolved {
        Resolved::Nothing => "nothing".to_owned(),
        Resolved::Ambiguous => "ambiguous".to_owned(),
        Resolved::Proc {
            params: p,
            packages,
            in_file,
        } => format!(
            "proc({}) [{}]{}",
            params(p.as_deref()),
            packages.join(" "),
            if in_file { " in-file" } else { "" }
        ),
    }
}

fn resolve(cx: &FileContext, namespace: &str, name: &str) -> String {
    show(cx.resolve_command(namespace, name))
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// [`Loads`] of exactly `names`.
fn loads(names: &[&str]) -> Loads {
    Loads {
        packages: set(names),
        anything: false,
    }
}

#[test]
fn resolve_across_files() {
    let main = source("lib.tcl");
    let lib = "namespace eval lib {}\nproc lib::add {a {b 0}} {}\n";
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::", "lib::add"), "proc(a,b=0) []");
    assert_eq!(resolve(&cx, "::", "::lib::add"), "proc(a,b=0) []");
    assert_eq!(resolve(&cx, "::lib", "add"), "proc(a,b=0) []");
    assert_eq!(resolve(&cx, "::", "add"), "nothing");
    assert_eq!(resolve(&cx, "::", "nope"), "nothing");
    // The file's own procs are in the file.
    let cx = context(&ws(&files, &[]), "/w/lib.tcl");
    assert_eq!(resolve(&cx, "::", "lib::add"), "proc(a,b=0) [] in-file");
    // A file nothing sources doesn't change it.
    let other = ("/w/other.tcl", "proc lib::add {} {}\n");
    let files = [files[0], files[1], other];
    let w = ws(&files, &[]);
    assert_eq!(
        resolve(&context(&w, "/w/main.tcl"), "::", "lib::add"),
        "proc(a,b=0) []"
    );
    assert_eq!(
        resolve(&context(&w, "/w/other.tcl"), "::", "lib::add"),
        "proc() [] in-file"
    );
}

/// The names whose tail changes once they are qualified: `a::` is looked up as
/// `::a`, and `:b` as `:::b`, whose tail is `b`.
#[test]
fn names_that_begin_or_end_in_colons() {
    let w = ws(
        &[
            ("/w/a.tcl", "proc a {x} {}\nproc :::b {y} {}\n"),
            ("/w/b.tcl", &source("a.tcl")),
        ],
        &[],
    );
    let cx = context(&w, "/w/b.tcl");
    assert_eq!(resolve(&cx, "::", "a::"), "proc(x) []");
    let single = resolve(&cx, "::", ":b");
    assert_eq!(resolve(&cx, "::", ":::b"), single);
    assert_ne!(single, "nothing");
    assert_eq!(resolve(&cx, "::", "c::"), "nothing");
    assert_eq!(resolve(&cx, "::", "::"), "nothing");
}

#[test]
fn ambiguous() {
    // Review Focus 3: two tools define `report` differently and both source
    // `shared.tcl`.
    let shared = "/w/shared.tcl";
    let a = format!("proc report {{x}} {{}}\n{SOURCE}.. shared.tcl]\n");
    let b = format!("proc report {{x y}} {{}}\n{SOURCE}.. shared.tcl]\n");
    let files = [
        ("/w/a/run.tcl", a.as_str()),
        ("/w/b/run.tcl", b.as_str()),
        (shared, "report 1\n"),
    ];
    let w = ws(&files, &[]);
    assert_eq!(resolve(&context(&w, shared), "::", "report"), "ambiguous");
    assert!(context(&w, shared).knows_command("::", "report"));
    assert_eq!(
        resolve(&context(&w, "/w/a/run.tcl"), "::", "report"),
        "proc(x) [] in-file"
    );
    assert_eq!(
        resolve(&context(&w, "/w/b/run.tcl"), "::", "report"),
        "proc(x,y) [] in-file"
    );
    // Two equal definitions agree.
    let b = format!("proc report {{x}} {{}}\n{SOURCE}.. shared.tcl]\n");
    let files = [files[0], ("/w/b/run.tcl", b.as_str()), files[2]];
    let w = ws(&files, &[]);
    assert_eq!(resolve(&context(&w, shared), "::", "report"), "proc(x) []");
}

#[test]
fn renamed_and_created_names_abstain() {
    // A visible `rename` or non-proc command with the name's tail may be
    // what runs (tclsh 8.6.14).
    let main = format!("{}interp alias {{}} aliased {{}} list\n", source("lib.tcl"));
    let lib = "proc helper {a} {}\nrename helper {}\nproc h2 {a b} {}\nrename h2 helper\nproc aliased {a} {}\nproc g {a b} {}\nnamespace eval ns {}\ninterp alias {} ns::g {} list\nproc plain {a} {}\n";
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::", "helper"), "ambiguous");
    assert_eq!(resolve(&cx, "::", "h2"), "ambiguous");
    assert_eq!(resolve(&cx, "::", "aliased"), "ambiguous");
    assert_eq!(resolve(&cx, "::ns", "g"), "ambiguous");
    assert_eq!(resolve(&cx, "::", "plain"), "proc(a) []");
    assert_eq!(resolve(&cx, "::", "nope"), "nothing");
    for name in ["helper", "aliased", "g", "nope"] {
        assert_eq!(cx.knows_command("::", name), name != "nope", "{name}");
    }
}

#[test]
fn unknown_namespace() {
    // A call in a namespace plume can't name resolves only to a global proc
    // that no other visible proc shares a tail with.
    let main = format!("proc ::run {{a}} {{}}\n{}", source("lib.tcl"));
    let lib = "namespace eval lib {}\nproc ::lib::add {a} {}\nproc ::add {} {}\n";
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "", "run"), "proc(a) [] in-file");
    assert_eq!(resolve(&cx, "", "add"), "ambiguous");
    assert_eq!(resolve(&cx, "", "::lib::add"), "proc(a) []");
    assert_eq!(resolve(&cx, "", "nope"), "nothing");
}

#[test]
fn namespace_path_and_import() {
    let util = "namespace eval util {\n    namespace export fmt\n    proc fmt {s} {}\n    proc hidden {} {}\n}\n";
    let main = format!(
        "{}namespace import util::*\nnamespace eval app {{namespace path ::util}}\n",
        source("util.tcl")
    );
    let files = [("/w/util.tcl", util), ("/w/main.tcl", main.as_str())];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::", "fmt"), "proc(s) []");
    assert_eq!(resolve(&cx, "::", "hidden"), "nothing");
    assert_eq!(resolve(&cx, "::app", "hidden"), "proc() []");
    assert_eq!(resolve(&cx, "::app", "fmt"), "proc(s) []");
    // tclsh: a path applies to relative qualified names too.
    let util = "namespace eval util {namespace eval sub {proc q {} {}}}\n";
    let main = format!(
        "{}namespace eval app {{namespace path ::util}}\n",
        source("util.tcl")
    );
    let files = [("/w/util.tcl", util), ("/w/main.tcl", main.as_str())];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::app", "sub::q"), "proc() []");
    // An imported command is a command of the importing namespace: a path
    // to it finds it, and another namespace can import it again.
    let util = "namespace eval util {namespace export *; proc fmt {s} {}}\n";
    let main = format!(
        "{}namespace eval mid {{namespace import ::util::*; namespace export *}}\nnamespace eval app {{namespace path ::mid}}\nnamespace eval top {{namespace import ::mid::*}}\n",
        source("util.tcl")
    );
    let files = [("/w/util.tcl", util), ("/w/main.tcl", main.as_str())];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::app", "fmt"), "proc(s) []");
    assert_eq!(resolve(&cx, "::top", "fmt"), "proc(s) []");
    assert_eq!(resolve(&cx, "::", "fmt"), "nothing");
    // An import of a pattern that doesn't match imports nothing.
    let main = format!("{}namespace import ::util::f\n", source("util.tcl"));
    let files = [("/w/util.tcl", util), ("/w/main.tcl", main.as_str())];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::", "fmt"), "nothing");
}

#[test]
fn computed_namespace_paths_exports_and_imports_abstain() {
    let util = "namespace eval util {\n    namespace export fmt\n    proc fmt {s} {}\n    proc hidden {} {}\n}\nproc ::fmt {a b} {}\n";
    let with = |main: &str| {
        let main = format!("{}{main}", source("util.tcl"));
        let files = [("/w/util.tcl", util), ("/w/main.tcl", main.as_str())];
        context(&ws(&files, &[]), "/w/main.tcl")
    };
    // A computed path: any namespace may come before `::`.
    let cx = with("namespace eval app {namespace path $p}\n");
    assert_eq!(resolve(&cx, "::app", "hidden"), "ambiguous");
    assert_eq!(resolve(&cx, "::app", "fmt"), "ambiguous");
    assert_eq!(resolve(&cx, "::app", "nope"), "nothing");
    assert_eq!(resolve(&cx, "::", "fmt"), "proc(a,b) []");
    // A computed export: an import may bring any of the namespace's procs.
    let cx = with(
        "namespace eval util {namespace export $names}\nnamespace eval app {namespace import ::util::*}\n",
    );
    assert_eq!(resolve(&cx, "::app", "hidden"), "ambiguous");
    assert_eq!(resolve(&cx, "::app", "fmt"), "proc(s) []");
    // A computed import: the namespace may have any visible proc.
    let cx = with("namespace eval app {namespace import $pattern}\n");
    assert_eq!(resolve(&cx, "::app", "fmt"), "ambiguous");
    assert_eq!(resolve(&cx, "::app", "nope"), "nothing");
    assert_eq!(resolve(&cx, "::", "hidden"), "nothing");
    // A computed subcommand may be any of them.
    let cx = with("namespace eval app {namespace $sub ::util::*}\n");
    assert_eq!(resolve(&cx, "::app", "fmt"), "ambiguous");
    // Any of them in a namespace plume can't name may be any namespace's.
    for (code, namespace, name) in [
        (
            "namespace eval $ns {namespace export *}\nnamespace import ::util::*\n",
            "::",
            "hidden",
        ),
        (
            "namespace eval $ns {namespace path ::util}\n",
            "::app",
            "fmt",
        ),
        (
            "namespace eval $ns {namespace import ::util::*}\n",
            "::app",
            "fmt",
        ),
    ] {
        let cx = with(code);
        assert_eq!(resolve(&cx, namespace, name), "ambiguous", "{code}");
        assert_eq!(resolve(&cx, namespace, "nope"), "nothing", "{code}");
    }
    // Two different literal paths of one namespace: the order is unknown.
    let cx = with(
        "namespace eval app {namespace path ::util}\nnamespace eval app {namespace path ::other}\n",
    );
    assert_eq!(resolve(&cx, "::app", "hidden"), "ambiguous");
}

#[test]
fn packages_of_procs() {
    let w = ws(W, &[]);
    let cx = context(&w, "/w/flow/run.tcl");
    assert_eq!(resolve(&cx, "::", "foo::x"), "proc() [foo]");
    assert_eq!(resolve(&cx, "::", "a"), "proc() []");
    let cx = context(&w, "/w/foo/impl.tcl");
    assert_eq!(resolve(&cx, "::", "foo::x"), "proc() [foo] in-file");
}

#[test]
fn required() {
    let w = ws(W, &[]);
    let cx = context(&w, "/w/lib/a.tcl");
    assert_eq!(cx.required_before, loads(&[]));
    assert_eq!(cx.required_in_chains, set(&["foo", "nosuch"]));
    // A root has nothing required before it.
    assert_eq!(context(&w, "/w/flow/run.tcl").required_before, loads(&[]));
    // The package's own files are entered by its require.
    assert_eq!(
        context(&w, "/w/foo/foo.tcl").required_before,
        loads(&["foo"])
    );
    assert_eq!(
        context(&w, "/w/foo/impl.tcl").required_before,
        loads(&["foo"])
    );
    let run = format!(
        "package require foo\n{}",
        RUN.replacen("package require foo\n", "", 1)
    );
    let files: Vec<(&str, &str)> = W
        .iter()
        .map(|&(path, text)| {
            if path == "/w/flow/run.tcl" {
                (path, run.as_str())
            } else {
                (path, text)
            }
        })
        .collect();
    let w = ws(&files, &[]);
    assert_eq!(context(&w, "/w/lib/a.tcl").required_before, loads(&["foo"]));
    // Probes and requires in procs may have run before the source, but aren't
    // evidence in the chains.
    let main = format!(
        "catch {{package require p1}}\nproc load {{}} {{package require p2}}\npackage require p3\n{}package require p4\n",
        source("lib.tcl")
    );
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", "")];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/lib.tcl");
    assert_eq!(cx.required_before, loads(&["p1", "p2", "p3"]));
    assert_eq!(cx.required_in_chains, set(&["p3", "p4"]));
    // Own requires are the file's.
    let cx = context(&w, "/w/main.tcl");
    let names: Vec<_> = cx.requires.iter().map(|r| r.name.clone()).collect();
    assert_eq!(names, ["p1", "p2", "p3", "p4"].map(|n| Some(n.to_owned())));
}

#[test]
fn required_through_chains_and_cycles() {
    // `required_before` unions every chain; a cycle doesn't loop.
    let a = format!("package require pa\n{}", source("c.tcl"));
    let b = format!("{}package require pb\n", source("c.tcl"));
    let c = format!("package require pc\n{}", source("d.tcl"));
    let d = source("c.tcl");
    let files = [
        ("/w/a.tcl", a.as_str()),
        ("/w/b.tcl", b.as_str()),
        ("/w/c.tcl", c.as_str()),
        ("/w/d.tcl", d.as_str()),
    ];
    let workspace = ws(&files, &[]);
    assert_eq!(
        context(&workspace, "/w/c.tcl").required_before,
        loads(&["pa", "pc"])
    );
    assert_eq!(
        context(&workspace, "/w/d.tcl").required_before,
        loads(&["pa", "pc"])
    );
    assert_eq!(
        context(&workspace, "/w/d.tcl").required_in_chains,
        set(&["pa", "pb", "pc"])
    );
}

#[test]
fn globals() {
    let main = format!(
        "set cfg 1\nproc init {{}} {{global g; set g 1}}\nputs $tool\n{}",
        source("lib.tcl")
    );
    let lib = "puts $cfg\nnamespace eval ns {variable v 1}\n";
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/lib.tcl");
    assert_eq!(cx.global_defined("::cfg"), Some(true));
    assert_eq!(cx.global_defined("::g"), Some(true));
    assert_eq!(cx.global_defined("::tool"), Some(true));
    assert_eq!(cx.global_defined("::typo"), Some(false));
    assert_eq!(cx.global_defined("::ns::v"), Some(true));
    // An outside read of the root is a global, not a namespace variable.
    assert_eq!(cx.global_defined("::ns::tool"), Some(false));
    // A standalone file gets the single-file rule.
    assert_eq!(context(&w, "/w/main.tcl").global_defined("::cfg"), None);
    // Dynamic global facts anywhere visible: nothing is known.
    let main = format!("{main}eval $s\n");
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let w = ws(&files, &[]);
    assert_eq!(context(&w, "/w/lib.tcl").global_defined("::typo"), None);
    // A variable of a namespace plume can't name may be any one's.
    let main = format!("namespace eval $n {{variable w 1}}\n{}", source("lib.tcl"));
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/lib.tcl");
    assert_eq!(cx.global_defined("::w"), Some(true));
    assert_eq!(cx.global_defined("::a::w"), Some(true));
    // A file sourced in a proc body runs in the proc's frame.
    let main = format!("proc load {{}} {{{}}}\n", source("lib.tcl").trim_end());
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/lib.tcl");
    assert!(cx.sourced_in_proc);
    assert_eq!(cx.global_defined("::typo"), None);
}

/// Global facts are unknown where a visible file may run code
/// plume can't read at global scope, or where the file's own code runs in
/// a namespace.
#[test]
fn globals_plume_cant_read() {
    let lib = "puts $x\n";
    let sourced = source("lib.tcl");
    for main in [
        format!("source $env(SETUP)\n{sourced}"),
        format!("source setup.tcl\n{sourced}"),
        format!("source /abs/none.tcl\n{sourced}"),
        format!("package require nosuch\n{sourced}"),
        format!("package require Tk\n{sourced}"),
        format!("catch {{package require nosuch}}\n{sourced}"),
        format!("proc p {{}} {{package require nosuch}}\n{sourced}"),
        format!("package require $p\n{sourced}"),
        format!("load ./tool.so\n{sourced}"),
        format!("auto_load tool_init\n{sourced}"),
        format!("namespace eval app {{{}}}\n", sourced.trim_end()),
        format!("namespace eval $n {{{}}}\n", sourced.trim_end()),
    ] {
        let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
        let w = ws(&files, &[]);
        assert_eq!(
            context(&w, "/w/lib.tcl").global_defined("::x"),
            None,
            "{main}"
        );
    }
    // In the checked file too.
    let main = sourced.clone();
    for lib in ["source $f\nputs $x\n", "package require nosuch\nputs $x\n"] {
        let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
        let w = ws(&files, &[]);
        assert_eq!(
            context(&w, "/w/lib.tcl").global_defined("::x"),
            None,
            "{lib}"
        );
    }
    // A bundled package, a source in a proc body (its code runs in the
    // proc's frame) and a found package are read.
    for main in [
        format!("package require http\n{sourced}"),
        format!("proc p {{}} {{source $f}}\n{sourced}"),
        format!("namespace eval :: {{{}}}\n", sourced.trim_end()),
    ] {
        let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
        let w = ws(&files, &[]);
        assert_eq!(
            context(&w, "/w/lib.tcl").global_defined("::x"),
            Some(false),
            "{main}"
        );
    }
}

/// Fix round 1: proc-frame and namespace sourcing are transitive.
#[test]
fn globals_of_files_sourced_through_a_frame() {
    let a = source("lib.tcl");
    for main in [
        format!("proc load {{}} {{{}}}\nload\n", source("a.tcl").trim_end()),
        format!("namespace eval app {{{}}}\n", source("a.tcl").trim_end()),
    ] {
        let files = [
            ("/w/main.tcl", main.as_str()),
            ("/w/a.tcl", a.as_str()),
            ("/w/lib.tcl", "puts $x\n"),
        ];
        let w = ws(&files, &[]);
        assert_eq!(
            context(&w, "/w/lib.tcl").global_defined("::x"),
            None,
            "{main}"
        );
    }
}

/// A constructor with an empty body is deleted (tclsh 8.6.14), so Shape's
/// has one.
const SHAPES: &str = "oo::class create Shape {\n    variable n\n    constructor {a} {set n $a}\n    method area {} {}\n    method Draw {} {}\n}\n";

fn shapes(extra: &str) -> Workspace {
    let shapes = format!("{SHAPES}{extra}");
    let sq = format!(
        "{}oo::class create Square {{superclass Shape; method side {{}} {{}}}}\n",
        source("shapes.tcl")
    );
    let files = [
        ("/w/shapes.tcl", shapes.as_str()),
        ("/w/sq.tcl", sq.as_str()),
    ];
    ws(&files, &[])
}

/// The exported and unexported method names of `view`, as `name` and
/// `-name`.
fn methods(view: &ClassView) -> Vec<String> {
    view.methods
        .iter()
        .map(|(name, info)| {
            if info.exported {
                name.clone()
            } else {
                format!("-{name}")
            }
        })
        .collect()
}

fn ctor(view: &ClassView) -> String {
    match &view.constructor {
        Ctor::Any => "any".to_owned(),
        Ctor::Unknown => "unknown".to_owned(),
        Ctor::Params(p) => format!("({})", params(p.as_deref())),
    }
}

#[test]
fn classes() {
    let w = shapes("");
    let cx = context(&w, "/w/sq.tcl");
    let square = cx.class("::", "Square").unwrap();
    assert_eq!(square.name, "Square");
    assert!(square.complete);
    assert_eq!(
        methods(&square),
        [
            "-<cloned>",
            "-Draw",
            "area",
            "destroy",
            "-eval",
            "side",
            "-unknown",
            "-variable",
            "-varname"
        ]
    );
    assert_eq!(params(square.methods["side"].params.as_deref()), "");
    assert_eq!(params(square.methods["destroy"].params.as_deref()), "");
    assert!(square.methods.values().all(|m| m.agreed));
    assert_eq!(ctor(&square), "(a)");
    assert_eq!(square.variables, Some(vec![]));
    assert_eq!(square.subclasses, Vec::<String>::new());
    let shape = cx.class("::", "Shape").unwrap();
    assert!(shape.complete);
    assert_eq!(shape.variables, Some(vec!["n".to_owned()]));
    assert_eq!(shape.subclasses, ["Square"]);
    // From the namespace a call is in, and by a qualified name.
    assert_eq!(cx.class("::app", "Shape").unwrap().name, "Shape");
    assert_eq!(cx.class("::", "::Shape").unwrap().name, "Shape");
    assert!(cx.class("::", "Nope").is_none());
    // `shapes.tcl` sees its subclass through the root that sources it.
    let cx = context(&w, "/w/shapes.tcl");
    assert_eq!(cx.class("::", "Shape").unwrap().subclasses, ["Square"]);
    // An unknown mixin makes the hierarchy incomplete.
    let w = shapes("oo::define Shape mixin Ext\n");
    let cx = context(&w, "/w/sq.tcl");
    assert!(!cx.class("::", "Square").unwrap().complete);
    assert!(!cx.class("::", "Shape").unwrap().complete);
    assert_eq!(ctor(&cx.class("::", "Square").unwrap()), "unknown");
    // No constructor in a complete hierarchy accepts anything.
    let w = shapes("oo::class create Plain\n");
    let cx = context(&w, "/w/sq.tcl");
    let plain = cx.class("::", "Plain").unwrap();
    assert!(plain.complete);
    assert_eq!(ctor(&plain), "any");
    assert_eq!(plain.variables, Some(vec![]));
}

#[test]
fn classes_merge_across_files() {
    // A class defined in two files, a method defined twice differently,
    // and a variable declared elsewhere.
    let w = shapes("oo::define Square {method side {x} {}; variable w; export Draw}\n");
    let cx = context(&w, "/w/sq.tcl");
    let square = cx.class("::", "Square").unwrap();
    assert!(!square.methods["side"].agreed);
    assert!(square.methods["area"].agreed);
    assert_eq!(square.variables, Some(vec!["w".to_owned()]));
    assert!(square.methods["Draw"].exported);
    // A computed variable declaration anywhere: the variables are unknown.
    let w = shapes("oo::define Square variable $v\n");
    let cx = context(&w, "/w/sq.tcl");
    assert_eq!(cx.class("::", "Square").unwrap().variables, None);
    // A class defined but created nowhere visible.
    let files = [("/w/main.tcl", "oo::define Ghost method m {} {}\n")];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    let ghost = cx.class("::", "Ghost").unwrap();
    assert!(!ghost.complete);
    assert_eq!(ghost.variables, None);
    assert_eq!(ctor(&ghost), "unknown");
    // A computed `oo::objdefine` anywhere visible.
    let w = shapes("oo::objdefine [self] method m {} {}\n");
    assert!(
        !context(&w, "/w/sq.tcl")
            .class("::", "Square")
            .unwrap()
            .complete
    );
    // An unexport anywhere in the hierarchy.
    let w = shapes("oo::define Shape unexport area\n");
    let cx = context(&w, "/w/sq.tcl");
    assert!(!cx.class("::", "Square").unwrap().methods["area"].exported);
}

#[test]
fn mixins_come_first() {
    // tclsh 8.6.14: `info class call C m` lists the mixins (and their
    // superclasses) of the class and of its superclasses before the class,
    // and `C new` takes a mixin's constructor arguments.
    let src = "oo::class create M {method m {} {}; constructor {x y} {next $x}}\noo::class create B {method m {a b c} {}; method b {} {}; constructor {a} {set a 1}}\noo::class create C {superclass B; mixin M; method m {a} {}}\n";
    let files = [("/w/main.tcl", src)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    let c = cx.class("::", "C").unwrap();
    assert!(c.complete);
    assert_eq!(params(c.methods["m"].params.as_deref()), "");
    assert_eq!(params(c.methods["b"].params.as_deref()), "");
    assert_eq!(ctor(&c), "(x,y)");
    assert_eq!(cx.class("::", "M").unwrap().subclasses, ["C"]);
    assert_eq!(cx.class("::", "B").unwrap().subclasses, ["C"]);
}

#[test]
fn objects() {
    let main = format!("{}obj m\n", source("lib.tcl"));
    let with = |lib: &str| {
        let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
        context(&ws(&files, &[]), "/w/main.tcl")
    };
    let cx = with("oo::class create C\nC create obj\n");
    assert_eq!(cx.object_class("::", "obj"), Some("C".to_owned()));
    assert_eq!(cx.object_class("::", "::obj"), Some("C".to_owned()));
    assert_eq!(cx.object_class("::", "nope"), None);
    assert!(cx.knows_command("::", "obj"));
    assert!(cx.knows_command("::", "C"));
    let cx = with("oo::class create C\nC create obj\noo::objdefine obj method x {} {}\n");
    assert_eq!(cx.object_class("::", "obj"), None);
    let cx = with("oo::class create C\nC create obj\nrename obj other\n");
    assert_eq!(cx.object_class("::", "obj"), None);
    let cx = with("oo::class create C\noo::class create D\nC create obj\nD create obj\n");
    assert_eq!(cx.object_class("::", "obj"), None);
    // `dict create a 1` makes no object of a class plume can find.
    let cx = with("dict create a 1\n");
    assert_eq!(cx.object_class("::", "a"), None);
}

#[test]
fn knows_command() {
    let lib = "proc lib::add {} {}\ninterp alias {} made {} list\n";
    let main = format!(
        "{}namespace eval $n {{proc hid {{}} {{}}}}\n",
        source("lib.tcl")
    );
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert!(cx.knows_command("::", "lib::add"));
    assert!(cx.knows_command("::", "made"));
    assert!(cx.knows_command("::x", "hid"));
    assert!(!cx.knows_command("::", "nope"));
}

#[test]
fn stops() {
    let index = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\npackage ifneeded op 1.0 [list load [file join $dir op.so]]\n";
    let main = format!(
        "{}package require foo\npackage require Thread\nnamespace import ::util::*\nnamespace import $p\nsource $f\npackage require op\npackage require nosuch\nsource rel.tcl\n",
        source("lib.tcl")
    );
    let files = [
        ("/w/main.tcl", main.as_str()),
        (
            "/w/lib.tcl",
            "namespace eval util {namespace export *; proc fmt {} {}}\n",
        ),
        ("/w/foo/pkgIndex.tcl", index),
        ("/w/foo/foo.tcl", ""),
    ];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/main.tcl");
    let lines: Vec<usize> = cx
        .resolved_stops
        .iter()
        .map(|r| main[..usize::from(r.start())].matches('\n').count() + 1)
        .collect();
    // An unfound relative `source` doesn't stop.
    assert_eq!(lines, [1, 2, 4, 9]);
    // The file's own stops don't make its commands unknowable.
    assert!(!cx.commands_unknowable);
    // Another file's unresolved stop does.
    assert!(context(&w, "/w/lib.tcl").commands_unknowable);
    // A resolved stop elsewhere doesn't.
    let main = format!("{}package require foo\n", source("lib.tcl"));
    let files = [("/w/main.tcl", main.as_str()), files[1], files[2], files[3]];
    let w = ws(&files, &[]);
    assert!(!context(&w, "/w/lib.tcl").commands_unknowable);
    // Nor does an unfound relative `source` elsewhere, but
    // one in a braced `ifneeded` script does.
    let rel = [
        ("/w/main.tcl", main.as_str()),
        ("/w/lib.tcl", "source rel.tcl\n"),
    ];
    assert!(!context(&ws(&rel, &[]), "/w/main.tcl").commands_unknowable);
    let index = "package ifneeded foo 1.0 {source foo.tcl}\n";
    let rel = [
        ("/w/main.tcl", "package require foo\n"),
        ("/w/foo/pkgIndex.tcl", index),
        ("/w/foo/foo.tcl", ""),
    ];
    let w = ws(&rel, &[]);
    assert_eq!(context(&w, "/w/foo/pkgIndex.tcl").resolved_stops, []);
    // A visible `load` or unknown handler does.
    for lib in ["load x.so\n", "proc unknown args {}\n"] {
        let files = [
            ("/w/main.tcl", main.as_str()),
            ("/w/lib.tcl", lib),
            files[2],
            files[3],
        ];
        let w = ws(&files, &[]);
        assert!(context(&w, "/w/main.tcl").commands_unknowable, "{lib}");
        assert!(!context(&w, "/w/lib.tcl").commands_unknowable, "{lib}");
    }
    // A braced `ifneeded` script's `source` is resolved when its file is
    // found.
    let index = "package ifneeded foo 1.0 {source /w/foo/foo.tcl}\n";
    let files = [("/w/foo/pkgIndex.tcl", index), ("/w/foo/foo.tcl", "")];
    let w = ws(&files, &[]);
    assert!(!context(&w, "/w/foo/foo.tcl").commands_unknowable);
    let index = "package ifneeded foo 1.0 {source /w/foo/gone.tcl}\npackage ifneeded bar 1.0 {source /w/foo/foo.tcl}\n";
    let files = [("/w/foo/pkgIndex.tcl", index), ("/w/foo/foo.tcl", "")];
    let w = ws(&files, &[]);
    assert!(context(&w, "/w/foo/foo.tcl").commands_unknowable);
}

#[test]
fn imports_from_unseen_namespaces_still_stop() {
    // `::msgcat` and `::tcl::mathop` have no visible procs: an import from
    // them brings commands plume can't see, so it stays a stop.
    let main = format!(
        "{}package require msgcat\nnamespace import ::msgcat::mc\nmc hi\nnamespace import ::tcl::mathop::*\n+ 1 2\nnamespace import ::util::* ::msgcat::*\nnamespace import ::util::fmt\n",
        source("lib.tcl")
    );
    let lib = "namespace eval util {namespace export *; proc fmt {} {}}\n";
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/main.tcl");
    let lines: Vec<usize> = cx
        .resolved_stops
        .iter()
        .map(|r| main[..usize::from(r.start())].matches('\n').count() + 1)
        .collect();
    assert_eq!(lines, [1, 8]);
    assert!(!cx.knows_command("::", "mc"));
    assert!(context(&w, "/w/lib.tcl").commands_unknowable);
}

#[test]
fn import_paths_are_followed_separately() {
    // tclsh 8.6.14: `::b` imports `f` without exporting it, `::c` imports
    // and exports it; `::a` imports both and gets `f` through `::c`.
    let src = "namespace eval d {namespace export f; proc f {x} {}}\nnamespace eval b {namespace import ::d::f}\nnamespace eval c {namespace import ::d::f; namespace export *}\nnamespace eval a {namespace import ::b::*; namespace import ::c::*}\n";
    let files = [("/w/main.tcl", src)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::a", "f"), "proc(x) [] in-file");
    assert_eq!(resolve(&cx, "::b", "f"), "proc(x) [] in-file");
    // Import graphs too large to follow abstain, and cycles end.
    let mut src = String::new();
    for i in 0..24 {
        writeln!(
            src,
            "namespace eval n{i} {{namespace export *; namespace import ::n{}::* ::n{}::*}}",
            i + 1,
            i + 2
        )
        .unwrap();
    }
    src.push_str("namespace eval n25 {namespace export *; proc g {} {}}\nnamespace eval n26 {namespace export *; namespace import ::n0::*}\n");
    let files = [("/w/main.tcl", src.as_str())];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(resolve(&cx, "::n0", "g"), "ambiguous");
    assert_eq!(resolve(&cx, "::n23", "g"), "proc() [] in-file");
    assert_eq!(resolve(&cx, "::n0", "nope"), "nothing");
}

#[test]
fn empty_constructors_are_deleted() {
    // tclsh 8.6.14: a constructor whose body is empty is deleted, so `E new`
    // and `E new 1 2 3` work; `{ }` keeps it; a subclass's empty one leaves
    // the superclass's (`should be "D new n"`).
    let src = "oo::class create E {constructor {a} {}}\noo::class create F {constructor {a} { }}\noo::class create B {constructor {n} {set n 1}}\noo::class create D {superclass B; constructor {} {}}\noo::class create G {constructor {a} {set a 1}}\noo::define G constructor {a b} {}\n";
    let files = [("/w/main.tcl", src)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(ctor(&cx.class("::", "E").unwrap()), "any");
    assert_eq!(ctor(&cx.class("::", "F").unwrap()), "(a)");
    assert_eq!(ctor(&cx.class("::", "D").unwrap()), "(n)");
    // In one file the last definition wins.
    assert_eq!(ctor(&cx.class("::", "G").unwrap()), "any");
    // Across files, an empty and a non-empty one: plume can't tell which
    // runs last.
    let lib = "oo::define H constructor {a} {}\n";
    let main = format!(
        "oo::class create H {{constructor {{a b}} {{set a 1}}}}\n{}",
        source("lib.tcl")
    );
    let files = [("/w/main.tcl", main.as_str()), ("/w/lib.tcl", lib)];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    assert_eq!(ctor(&cx.class("::", "H").unwrap()), "(?)");
}

/// Whether a method can be called from outside, along the hierarchy: each
/// row was checked in tclsh 8.6.17 as `[C new] m`.
#[test]
fn unexports_along_the_hierarchy() {
    const P: &str = "oo::class create P {method m {} {}}\n";
    const H: &str = "oo::class create H {method m {} {}; unexport m}\n";
    const X: &str = "oo::class create X {unexport m destroy}\n";
    for (class, m) in [
        ("{superclass H}", false),
        ("{superclass P; unexport m}", false),
        // The class nearest to the object that names the method decides.
        ("{superclass H; method m {} {}}", true),
        ("{superclass H; export m}", true),
        ("{superclass H; mixin H}", false),
        // A mixin only adds: what it hides, the class can still show, and
        // what it shows, the class can't hide.
        ("{mixin H}", false),
        ("{mixin H; method m {} {}}", true),
        ("{superclass P; mixin H}", true),
        ("{superclass P; mixin X}", true),
        ("{mixin P; method m {} {}; unexport m}", true),
        ("{superclass Q; unexport m}", false),
        // So does each of several superclasses.
        ("{superclass H P}", true),
        ("{superclass P H}", true),
        ("{superclass Mid P}", true),
    ] {
        let src = format!(
            "{P}{H}{X}oo::class create Mid {{superclass H}}\noo::class create Q {{mixin P}}\noo::class create C {class}\n"
        );
        let files = [("/w/main.tcl", src.as_str())];
        let cx = context(&ws(&files, &[]), "/w/main.tcl");
        let view = cx.class("::", "C").unwrap();
        assert!(view.complete, "{class}");
        assert_eq!(view.methods["m"].exported, m, "{class}");
        assert!(view.methods["destroy"].exported, "{class}");
    }
    for (class, destroy) in [("{superclass X}", false), ("{mixin X}", true)] {
        let src = format!("{X}oo::class create C {class}\n");
        let files = [("/w/main.tcl", src.as_str())];
        let cx = context(&ws(&files, &[]), "/w/main.tcl");
        let view = cx.class("::", "C").unwrap();
        assert_eq!(view.methods["destroy"].exported, destroy, "{class}");
    }
    // The `unexport` of another file may run before the method's definition,
    // which exports it.
    let main = format!(
        "{}oo::class create C {{method m {{}} {{}}; method n {{}} {{}}; unexport n}}\n",
        source("lib.tcl")
    );
    let files = [
        ("/w/main.tcl", main.as_str()),
        (
            "/w/lib.tcl",
            "catch {oo::define C unexport m}\noo::define C unexport m n\n",
        ),
    ];
    let cx = context(&ws(&files, &[]), "/w/main.tcl");
    let view = cx.class("::", "C").unwrap();
    assert!(view.methods["m"].exported);
    assert!(!view.methods["n"].exported);
}

/// What a file sourced or required before the edge loads
/// counts too, at any depth, and each own edge says what its files
/// require.
#[test]
fn required_by_earlier_edges() {
    let main = format!(
        "{}{}{}package require p4\n",
        source("setup.tcl"),
        source("lib.tcl"),
        source("late.tcl")
    );
    let files = [
        ("/w/main.tcl", main.as_str()),
        (
            "/w/setup.tcl",
            &*format!("package require p1\n{}", source("deeper.tcl")),
        ),
        (
            "/w/deeper.tcl",
            "catch {package require p2}\nproc f {} {package require p3}\n",
        ),
        ("/w/lib.tcl", "package require own\n"),
        ("/w/late.tcl", "package require p5\n"),
    ];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/lib.tcl");
    assert_eq!(cx.required_before, loads(&["p1", "p2", "p3"]));
    assert_eq!(cx.required_in_chains, set(&["own", "p1", "p4", "p5"]));
    let cx = context(&w, "/w/main.tcl");
    assert_eq!(cx.required_before, Loads::default());
    let edges: Vec<(String, Vec<String>)> = cx
        .required_by_edges
        .iter()
        .map(|(range, loads)| {
            assert!(!loads.anything);
            (
                main[*range].lines().next().unwrap_or_default().to_owned(),
                loads.packages.iter().cloned().collect(),
            )
        })
        .collect();
    let line = |file: &str| source(file).trim_end().to_owned();
    let names = |n: &[&str]| n.iter().map(|&n| n.to_owned()).collect::<Vec<_>>();
    assert_eq!(
        edges,
        [
            (line("setup.tcl"), names(&["p1", "p2", "p3"])),
            (line("lib.tcl"), names(&["own"])),
            (line("late.tcl"), names(&["p5"])),
        ]
    );
    assert_eq!(FileContext::standalone().required_by_edges, []);
    assert_eq!(cx.dynamic_loads, []);
}

/// What a chain may have loaded but plume can't name, and
/// the packages of the files an earlier edge reaches.
#[test]
fn loads_plume_cant_name() {
    let index = "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n";
    for (first, setup) in [
        (
            source("setup.tcl"),
            "foreach p {foo} {package require $p}\n",
        ),
        (source("setup.tcl"), "eval $s\n"),
        (source("setup.tcl"), "source rel.tcl\n"),
        ("source $f\n".to_owned(), ""),
        ("source rel.tcl\n".to_owned(), ""),
        ("load x.so\n".to_owned(), ""),
    ] {
        let main = format!("{first}{}", source("lib.tcl"));
        let files = [
            ("/w/main.tcl", main.as_str()),
            ("/w/setup.tcl", setup),
            ("/w/lib.tcl", ""),
        ];
        let w = ws(&files, &[]);
        let cx = context(&w, "/w/lib.tcl");
        assert!(cx.required_before.anything, "{main} / {setup}");
        assert!(cx.required_before.may_load("anything"), "{main} / {setup}");
    }
    // The packages of the files an earlier edge reaches.
    let main = format!("{}{}", source("foo foo.tcl"), source("lib.tcl"));
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/foo/pkgIndex.tcl", index),
        ("/w/foo/foo.tcl", "proc foo::run {} {}\n"),
        ("/w/lib.tcl", ""),
    ];
    let w = ws(&files, &[]);
    assert_eq!(context(&w, "/w/lib.tcl").required_before, loads(&["foo"]));
    let cx = context(&w, "/w/main.tcl");
    let edges: Vec<&Loads> = cx.required_by_edges.iter().map(|(_, l)| l).collect();
    assert_eq!(edges, [&loads(&["foo"]), &loads(&[])]);
    // The file's own commands that may load packages plume can't name.
    let main = "source $f\nsource rel.tcl\neval $s\npackage require $p\nset x 1\n";
    let w = ws(&[("/w/main.tcl", main)], &[]);
    let cx = context(&w, "/w/main.tcl");
    let own: Vec<&str> = cx.dynamic_loads.iter().map(|r| &main[*r]).collect();
    assert_eq!(
        own,
        [
            "source $f",
            "source rel.tcl",
            "eval $s",
            "package require $p"
        ]
    );
}

#[test]
fn late_sources_see_every_require() {
    // A `source` in a proc runs when the proc is called, after any of the
    // file's load-time requires.
    let main = format!(
        "proc load {{}} {{{}}}\npackage require foo\nload\n",
        source("x.tcl").trim_end()
    );
    let files = [("/w/main.tcl", main.as_str()), ("/w/x.tcl", "")];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/x.tcl");
    assert_eq!(cx.required_before, loads(&["foo"]));
    assert_eq!(cx.required_in_chains, set(&["foo"]));
    // So does a callback's.
    let main = "after idle {source /w/x.tcl}\npackage require foo\n";
    let files = [("/w/main.tcl", main), ("/w/x.tcl", "")];
    let w = ws(&files, &[]);
    assert_eq!(context(&w, "/w/x.tcl").required_before, loads(&["foo"]));
}

#[test]
fn copied_from_the_graph() {
    let w = ws(W, &[]);
    let cx = context(&w, "/w/flow/run.tcl");
    assert_eq!(cx.membership, Membership::Standalone);
    assert!(!cx.sourced_in_proc);
    assert_eq!(
        cx.missing_sources,
        w.missing_sources(Path::new("/w/flow/run.tcl"))
    );
    assert_eq!(
        cx.missing_packages,
        w.missing_packages(Path::new("/w/flow/run.tcl"))
    );
    assert_eq!(context(&w, "/w/lib/a.tcl").membership, Membership::Reached);
    // A file outside the workspace has the standalone context.
    let cx = context(&w, "/elsewhere/x.tcl");
    assert_eq!(cx.membership, Membership::Outside);
    assert_eq!(resolve(&cx, "::", "a"), "nothing");
}

#[test]
fn standalone_context_is_empty() {
    let cx = FileContext::standalone();
    assert_eq!(cx.membership, Membership::Outside);
    assert!(!cx.sourced_in_proc);
    assert!(!cx.commands_unknowable);
    assert!(cx.requires.is_empty() && cx.resolved_stops.is_empty());
    assert!(cx.required_before == Loads::default() && cx.required_in_chains.is_empty());
    assert_eq!(resolve(&cx, "::", "set"), "nothing");
    assert!(!cx.knows_command("::", "x"));
    assert_eq!(cx.global_defined("::x"), None);
    assert!(cx.class("::", "C").is_none());
    assert_eq!(cx.object_class("::", "o"), None);
}

proptest! {
    /// Any text in a workspace whose files source each other and
    /// themselves, and require each other as packages, gives every file a
    /// context without panicking.
    #[test]
    fn never_panics(a in token_soup(), b in token_soup()) {
        let a = format!("source [info script]\nsource b.tcl\npackage require b\n{a}");
        let b = format!("source /w/a.tcl\npackage ifneeded b 1.0 [list source [file join $dir b.tcl]]\n{b}");
        let files = [("/w/a.tcl", a.as_str()), ("/w/b.tcl", b.as_str())];
        let w = ws(&files, &["/w", "/ext"]);
        for file in ["/w/a.tcl", "/w/b.tcl"] {
            let cx = w.context(Path::new(file));
            for name in ["a", "b", "::x", "ns::y", "C", "o"] {
                for ns in ["::", "", "::ns"] {
                    // Only that it returns is asked.
                    std::hint::black_box((
                        cx.resolve_command(ns, name),
                        cx.knows_command(ns, name),
                        cx.class(ns, name),
                        cx.object_class(ns, name),
                    ));
                }
                std::hint::black_box(cx.global_defined(&format!("::{name}")));
            }
        }
    }
}

/// The reach a proc gets from the methods its body may call: one
/// frame less than they reach, and none of a method that reaches one.
#[test]
fn calls_that_reach_through_methods() {
    let class = "oo::class create C {method m {} {uplevel 2 {set x 1}}}\noo::class create N {method m {} {uplevel 1 {set x 1}}}\noo::class create S {superclass C}\nC create far\nN create near\n";
    let main = format!("{}{}", source("c.tcl"), source("p.tcl"));
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/c.tcl", class),
        (
            "/w/p.tcl",
            "proc named {} {far m}\nproc typed {} {set o [S new]; $o m}\nproc untyped {o} {$o m}\nproc possible {l} {fic p $l {far m}}\nproc tail {} {tailcall near m}\nproc tail2 {} {tailcall far m}\nproc calls2 {} {tail2}\nproc nothing {} {tailcall nosuch}\nproc near1 {} {near m}\nproc typed1 {} {set o [N new]; $o m}\nproc none {} {puts hi}\nproc info {} {uplevel 1 {set q 1}}\nnamespace eval ns {proc list {} {uplevel 1 {set q 1}}}\n",
        ),
    ];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/main.tcl");
    for name in [
        "named", "typed", "untyped", "possible", "tail", "tail2", "calls2", "nothing", "far",
        "near",
    ] {
        assert!(cx.call_reaches("::", name, false), "{name}");
    }
    for name in ["near1", "typed1", "none"] {
        assert!(!cx.call_reaches("::", name, false), "{name}");
    }
    // A bundled name, where a visible proc serves it and where none does.
    assert!(cx.may_be_proc("::", "info"));
    assert!(cx.may_be_proc("::ns", "list"));
    assert!(!cx.may_be_proc("::", "list"));
    assert!(!cx.may_be_proc("::ns", "::list"));
}

/// The reach a proc body sees, closed over the calls of every visible
/// file: `b` reaches two frames up, so `c`, which calls it, reaches one,
/// and `a`, which calls `c`, none.
#[test]
fn calls_that_reach_through_other_files() {
    let main = format!(
        "{}{}{}{}",
        source("b.tcl"),
        source("c.tcl"),
        source("a.tcl"),
        source("other.tcl")
    );
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/b.tcl", "proc b {} {uplevel 2 {set x 1}}\n"),
        ("/w/c.tcl", "proc c {} {b}\n"),
        ("/w/a.tcl", "proc a {} {c}\n"),
        (
            "/w/other.tcl",
            "proc def {n} {upvar 1 $n v}\nproc pass {n} {def $n}\nproc fixed {} {def x}\nproc note {} {puts hi}\nproc deep {} {uplevel 3 {}}\nproc one {l} {fic p $l {deep}}\nproc two {} {one 1}\nproc three {} {two}\n",
        ),
    ];
    let w = ws(&files, &[]);
    let cx = context(&w, "/w/main.tcl");
    let reaches = |name: &str, computed: bool| cx.call_reaches("::", name, computed);
    assert!(reaches("b", false));
    assert!(reaches("c", false));
    assert!(!reaches("a", false));
    // By its arguments, only for a call that computes one.
    assert!(reaches("def", true));
    assert!(!reaches("def", false));
    // `def` links a variable of `pass`'s frame, not of its caller's.
    assert!(!reaches("pass", true));
    assert!(!reaches("fixed", true));
    assert!(!reaches("note", true));
    assert!(!reaches("nosuch", true));
    // Through a call in a possible script, a frame less each time.
    assert!(reaches("one", false) && reaches("two", false));
    assert!(!reaches("three", false));
    assert!(!FileContext::standalone().call_reaches("::", "b", true));
}
