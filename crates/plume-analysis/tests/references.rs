//! The uses of a name, and the calls of a body. A row marks the cursor with
//! `§`; the marker is removed from the text before the file is analyzed.
//! A use is a line `kind place`, with the place of its name; a place the
//! search can't prove is a line `? place`.
//!
//! Every row that depends on how Tcl runs a name was checked against
//! tclsh 8.6 (see the phase's findings).

mod common;

use common::Fixture;
use plume_analysis::{Caller, Navigation, Referent, UseKind, Uses};
use plume_syntax::TextSize;
use proptest::prelude::*;

fn kind(kind: UseKind) -> &'static str {
    match kind {
        UseKind::Definition => "def",
        UseKind::Call => "call",
        UseKind::Read => "read",
        UseKind::Write => "write",
        UseKind::Other => "other",
    }
}

fn found(f: &Fixture) -> Option<Uses> {
    f.nav(|nav, texts| nav.uses_at(f.at, texts))
}

/// The uses at the cursor, then the places that can't be proven.
fn show(f: &Fixture) -> Vec<String> {
    let Some(uses) = found(f) else {
        return Vec::new();
    };
    let mut out: Vec<String> = uses
        .uses
        .iter()
        .map(|u| {
            format!(
                "{} {}",
                kind(u.kind),
                f.place(u.site.path.as_deref(), u.name)
            )
        })
        .collect();
    out.extend(uses.unproven.iter().map(|s| format!("? {}", f.site(s))));
    out
}

fn alone(marked: &str) -> Vec<String> {
    show(&Fixture::alone(marked))
}

fn rows(rows: &[(&str, &[&str])]) {
    for (marked, expected) in rows {
        assert_eq!(alone(marked), *expected, "{marked:?}");
    }
}

#[test]
fn a_proc_is_found_by_its_definition_and_every_call() {
    rows(&[
        (
            "proc f {} {}\n§f\nf\n",
            &["def -:1:f", "call -:2:f", "call -:3:f"],
        ),
        // From the definition's name word.
        ("proc §f {} {}\nf\n", &["def -:1:f", "call -:2:f"]),
        // In a command substitution, a script and a quoted word.
        (
            "proc f {} {}\nputs [§f]\nif {1} { f }\nputs \"[f]\"\n",
            &["def -:1:f", "call -:2:f", "call -:3:f", "call -:4:f"],
        ),
    ]);
}

#[test]
fn conditional_definitions_and_their_calls_are_one_closure() {
    rows(&[(
        "proc f {a} {}\nif {1} { proc f {a b} {} }\n§f 1\n",
        &["def -:1:f", "def -:2:f", "call -:3:f"],
    )]);
}

#[test]
fn a_call_in_a_namespace_runs_the_namespaces_proc() {
    rows(&[
        // Only the tail is a use's name; a call outside the namespace that
        // names no proc is a place plume can't prove.
        (
            "namespace eval ns {\n    proc f {} {}\n    f\n}\n§::ns::f\nf\n",
            &["def -:2:f", "call -:3:f", "call -:5:f", "? -:6:f"],
        ),
        // The global proc is not the namespace's.
        (
            "proc f {} {}\nnamespace eval ns {\n    proc f {} {}\n    f\n}\n§f\n",
            &["def -:1:f", "call -:6:f"],
        ),
    ]);
}

#[test]
fn a_call_in_the_body_of_an_unknown_command_is_a_use() {
    rows(&[(
        "proc f {c} {}\nforeach_in_collection c $cells { §f $c }\n",
        &["def -:1:f", "call -:2:f"],
    )]);
}

#[test]
fn a_bundled_command_a_source_path_and_a_nameless_word_have_no_uses() {
    for marked in [
        "§puts hi\n",
        "§source lib.tcl\n",
        "package require §foo\n",
        "§unknown_thing 1\n",
        "set x §1\n",
    ] {
        assert_eq!(alone(marked), Vec::<String>::new(), "{marked:?}");
    }
}

#[test]
fn the_words_the_search_cannot_prove_are_listed() {
    rows(&[
        (
            "proc f {} {}\nlsort -command f $l\nputs \"f $x\"\n§f\n",
            &["def -:1:f", "call -:4:f", "? -:2:f", "? -:3:f"],
        ),
        // A comment is no place.
        (
            "proc f {} {}\n# call f later\n§f\n",
            &["def -:1:f", "call -:3:f"],
        ),
    ]);
}

#[test]
fn a_local_is_found_by_every_word_that_names_it_in_its_scope() {
    rows(&[
        (
            "proc p {a} {\n    set §x 1\n    incr x\n    puts $x\n    puts ${x}\n    puts $x(i)\n    foreach {k x} $a {}\n}\nproc q {x} { puts $x }\n",
            &[
                "write -:2:x",
                "write -:3:x",
                "read -:4:x",
                "read -:5:x",
                "read -:6:x",
                "write -:7:x",
            ],
        ),
        // A parameter is a definition.
        (
            "proc p {§x} {\n    puts $x\n}\nproc q {x} { puts $x }\n",
            &["def -:1:x", "read -:2:x"],
        ),
    ]);
}

#[test]
fn a_global_is_found_through_the_links_to_it() {
    rows(&[
        (
            "set §g 1\nproc a {} { global g; puts $g }\nproc b {} { puts $g }\n",
            &["write -:1:g", "other -:2:g", "read -:2:g"],
        ),
        // The other word of `upvar #0` is a use of the global; the alias is
        // a local of its own.
        (
            "set §o 1\nproc a {} { upvar #0 o x; puts $x }\n",
            &["write -:1:o", "other -:2:o"],
        ),
    ]);
}

#[test]
fn a_global_linked_in_two_procs_is_found_with_the_top_level_writes() {
    rows(&[(
        "set §g 1\nproc a {} { global g; incr g }\nproc b {} { global g; puts $g }\nset g 2\n",
        &[
            "write -:1:g",
            "other -:2:g",
            "write -:2:g",
            "other -:3:g",
            "read -:3:g",
            "write -:4:g",
        ],
    )]);
}

#[test]
fn a_method_called_through_a_typed_object_is_found() {
    rows(&[(
        "oo::class create C {\n    method m {} {}\n}\nset o [C new]\n$o §m\n",
        &["def -:2:m", "call -:5:m"],
    )]);
}

#[test]
fn an_upvar_alias_is_a_local_of_its_scope() {
    rows(&[(
        "proc p {} {\n    upvar 1 a §x\n    puts $x\n}\n",
        &["other -:2:x", "read -:3:x"],
    )]);
}

#[test]
fn a_class_is_found_through_create_superclass_and_new() {
    rows(&[(
        "oo::class create §C {}\noo::class create D {\n    superclass C\n}\nC new\nC create o\n",
        &["def -:1:C", "other -:3:C", "call -:5:C", "call -:6:C"],
    )]);
}

#[test]
fn a_method_is_found_with_its_definition_and_my_calls() {
    rows(&[(
        "oo::class create C {\n    method §m {} { my m }\n    method n {} { my m }\n}\n",
        &["def -:2:m", "call -:2:m", "call -:3:m"],
    )]);
}

fn in_workspace(files: &[(&str, &str)], package_paths: &[&str]) -> Vec<String> {
    show(&Fixture::in_workspace(files, package_paths))
}

#[test]
fn a_proc_is_found_in_a_sourced_file_and_in_a_file_nothing_sources() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "source lib/a.tcl\nf\n"),
                ("/w/lib/a.tcl", "proc f {} {}\n§f\n"),
                ("/w/other.tcl", "f\nproc g {} {}\n"),
            ],
            &[],
        ),
        [
            "def -:1:f",
            "call -:2:f",
            "call /w/main.tcl:2:f",
            "call /w/other.tcl:1:f"
        ]
    );
}

#[test]
fn two_procs_of_one_name_that_no_call_shares_are_kept_apart() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/a/x.tcl", "proc report {} {}\n§report\n"),
                ("/w/b/y.tcl", "proc report {} {}\nreport\n"),
            ],
            &[],
        ),
        ["def -:1:report", "call -:2:report"]
    );
}

#[test]
fn a_global_is_found_where_it_is_set_read_and_linked() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "set §g 1\nsource lib.tcl\n"),
                ("/w/lib.tcl", "puts $g\nproc p {} { global g; incr g }\n"),
                ("/w/other.tcl", "proc q {} { global g; puts $g }\n"),
            ],
            &[],
        ),
        [
            "read /w/lib.tcl:1:g",
            "other /w/lib.tcl:2:g",
            "write /w/lib.tcl:2:g",
            "write -:1:g",
            "other /w/other.tcl:1:g",
            "read /w/other.tcl:1:g",
        ]
    );
}

#[test]
fn a_method_overridden_in_a_subclass_of_another_file_is_found_with_it() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/a.tcl", "oo::class create A {\n    method m {} {}\n}\n"),
                (
                    "/w/b.tcl",
                    "source a.tcl\noo::class create B {\n    superclass A\n    method m {} {}\n}\nset o [A new]\n$o §m\n",
                ),
            ],
            &[],
        ),
        ["def /w/a.tcl:2:m", "def -:4:m", "call -:7:m"]
    );
}

#[test]
fn a_package_procs_uses_are_those_of_the_own_files() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "package require foo\nfoo::§x\n"),
                ("/w/other.tcl", "foo::x\n"),
                (
                    "/p/foo/pkgIndex.tcl",
                    "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n",
                ),
                ("/p/foo/foo.tcl", "proc foo::x {} {}\n"),
            ],
            &["/p"],
        ),
        ["call -:2:x", "? /w/other.tcl:1:x"]
    );
}

#[test]
fn a_document_in_no_workspace_finds_the_uses_within_itself() {
    assert_eq!(
        alone("proc f {} {}\nproc g {} { f }\n§f\n"),
        ["def -:1:f", "call -:2:f", "call -:3:f"]
    );
}

/// What a caller is, as a line.
fn caller(caller: &Caller) -> String {
    match caller {
        Caller::Proc(p) => format!("proc {}", p.qualified),
        Caller::Method(m) => match m.member.kind {
            plume_analysis::MemberKind::Constructor => format!("constructor {}", m.class),
            _ => format!("method {}::{}", m.class, m.member.name),
        },
        Caller::File(None) => "file -".to_owned(),
        Caller::File(Some(path)) => format!("file {}", path.display()),
    }
}

/// The calls of the name at the cursor, each with what it is made from.
fn callers(f: &Fixture) -> Vec<String> {
    let Some(uses) = found(f) else {
        return Vec::new();
    };
    uses.uses
        .iter()
        .filter(|u| u.kind == UseKind::Call)
        .map(|u| {
            format!(
                "{} from {}",
                f.place(u.site.path.as_deref(), u.name),
                u.caller.as_ref().map_or("?".to_owned(), caller)
            )
        })
        .collect()
}

#[test]
fn a_call_is_made_from_a_proc_a_method_a_constructor_a_lambda_and_a_file() {
    assert_eq!(
        callers(&Fixture::alone(
            "proc §f {} {}\nproc p {} { f }\nf\noo::class create C {\n    constructor {} { f }\n    method m {} { f }\n}\nproc q {} {\n    apply {{} { f }}\n}\n"
        )),
        [
            "-:2:f from proc ::p",
            "-:3:f from file -",
            "-:5:f from constructor ::C",
            "-:6:f from method ::C::m",
            "-:9:f from proc ::q",
        ]
    );
}

#[test]
fn a_call_in_another_file_is_made_from_that_file_or_a_proc_of_it() {
    assert_eq!(
        callers(&Fixture::in_workspace(
            &[
                ("/w/main.tcl", "source lib/a.tcl\nf\nproc q {} { f }\n"),
                ("/w/lib/a.tcl", "proc §f {} {}\nproc p {} { f }\n"),
            ],
            &[],
        )),
        [
            "-:2:f from proc ::p",
            "/w/main.tcl:2:f from file /w/main.tcl",
            "/w/main.tcl:3:f from proc ::q",
        ]
    );
}

/// The procs and methods the body of the definition at the cursor calls,
/// each with its call words.
fn callees(f: &Fixture) -> Option<Vec<String>> {
    let callees = f.nav(|nav, _| nav.calls_from(f.at))?;
    let mut out = Vec::new();
    for callee in callees {
        let head = match &callee.referent {
            Referent::Procs(procs) => format!("proc {}", procs[0].qualified),
            Referent::Methods(methods) => {
                format!("method {}::{}", methods[0].class, methods[0].member.name)
            }
            other => panic!("not a callee: {other:?}"),
        };
        let calls: Vec<String> = callee
            .calls
            .iter()
            .map(|&range| f.place(None, range))
            .collect();
        out.push(format!("{head} <- {}", calls.join(" ")));
    }
    Some(out)
}

#[test]
fn the_calls_of_a_body_are_one_item_per_definition() {
    assert_eq!(
        callees(&Fixture::alone(
            "proc g {} {}\nproc g {a} {}\nproc h {} {}\nproc §p {} {\n    g\n    h\n    h\n    puts hi\n    foreach_in_collection c $x { h }\n    proc inner {} { h }\n}\n"
        )),
        Some(vec![
            "proc ::g <- -:5:g".to_owned(),
            "proc ::g <- -:5:g".to_owned(),
            "proc ::h <- -:6:h -:7:h -:9:h".to_owned(),
        ])
    );
}

#[test]
fn a_method_calls_methods_through_my_and_is_a_caller_never_a_callee() {
    assert_eq!(
        callees(&Fixture::alone(
            "oo::class create C {\n    method §m {} { my n }\n    method n {} {}\n    constructor {} { my n }\n}\n"
        )),
        Some(vec!["method ::C::n <- -:2:n".to_owned()])
    );
}

#[test]
fn calls_from_a_word_that_is_no_definition_is_none() {
    assert_eq!(callees(&Fixture::alone("proc p {} {}\n§p\n")), None);
    assert_eq!(callees(&Fixture::alone("§puts hi\n")), None);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// No offset of any text makes the search panic.
    #[test]
    fn the_search_never_panics(src in common::token_soup()) {
        let model = common::model(&src);
        let navigation = Navigation {
            model: &model,
            registry: &common::REGISTRY,
            path: None,
            workspace: None,
        };
        for (at, _) in src.char_indices() {
            let at = TextSize::try_from(at).unwrap();
            std::hint::black_box(navigation.uses_at(at, None));
            std::hint::black_box(navigation.calls_from(at));
        }
    }
}

#[test]
fn the_proven_uses_of_an_arm_that_never_runs_are_listed() {
    rows(&[
        (
            "proc §f {} {}\nif 0 {\n    f\n    puts f\n}\nf\n",
            &["def -:1:f", "call -:3:f", "call -:6:f"],
        ),
        (
            "proc p {} {\n    set §v 1\n    if 0 {set v 2; puts $v}\n}\n",
            &["write -:2:v", "write -:3:v", "read -:3:v"],
        ),
    ]);
}

// tclsh 8.6: the body runs in the frame of the proc, so its `global` links
// there.
#[test]
fn a_global_of_a_guessed_script_links_the_scope_it_runs_in() {
    rows(&[(
        "set §g 1\nproc p {l} { each c $l { global g; puts $g } }\n",
        &["write -:1:g", "other -:2:g", "read -:2:g"],
    )]);
}

#[test]
fn a_global_written_in_a_namespace_is_found_there() {
    rows(&[(
        "set §y 1\nnamespace eval ns { set y 2; puts $y }\n",
        &["write -:1:y", "write -:2:y", "read -:2:y"],
    )]);
}
