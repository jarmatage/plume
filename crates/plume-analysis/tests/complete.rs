//! What a position of a file completes to. A row marks the cursor with `§`;
//! the marker is removed from the text before the file is analyzed, as in
//! `navigate.rs`.
//!
//! A cell is the typed part, `typed "str"`, then one line per item,
//! `label Kind rank detail` (`-` for no detail). Rows over a long list show
//! `Kind rank: labels...` per kind and rank instead.
//!
//! Which name a call resolves to was checked against tclsh 8.6.17 (a call
//! in `namespace eval ns` runs `::ns::f` for `f`, and `::ns::sub::h` for
//! `sub::h`).

mod common;

use std::path::Path;

use common::{REGISTRY, model, ws};
use plume_analysis::{Completion, CompletionKind, Completions, Navigation, Workspace};
use plume_syntax::TextSize;
use proptest::prelude::*;

const CURSOR: char = '§';

fn split(text: &str) -> (String, TextSize) {
    let at = text.find(CURSOR).expect("a row has a cursor");
    let mut clean = text.to_owned();
    clean.remove(at);
    (clean, TextSize::try_from(at).unwrap())
}

fn typed(text: &str, c: &Completions) -> String {
    format!(
        "typed {:?}",
        &text[usize::from(c.range.start())..usize::from(c.range.end())]
    )
}

fn item(c: &Completion) -> String {
    format!(
        "{} {:?} {} {}",
        c.label,
        c.kind,
        c.rank,
        c.detail.as_deref().unwrap_or("-")
    )
}

/// The cell of `completions`: every item.
fn full(text: &str, completions: Option<Completions>) -> Vec<String> {
    let Some(c) = completions else {
        return Vec::new();
    };
    let mut out = vec![typed(text, &c)];
    out.extend(c.items.iter().map(item));
    out
}

/// The cell of `completions`: the labels, by kind and rank.
fn labels(text: &str, completions: Option<Completions>) -> Vec<String> {
    let Some(c) = completions else {
        return Vec::new();
    };
    let mut out = vec![typed(text, &c)];
    let mut group: Option<(String, Vec<&str>)> = None;
    for i in &c.items {
        let key = format!("{:?} {}", i.kind, i.rank);
        match &mut group {
            Some((k, names)) if *k == key => names.push(&i.label),
            _ => {
                if let Some((k, names)) = group.take() {
                    out.push(format!("{k}: {}", names.join(" ")));
                }
                group = Some((key, vec![&i.label]));
            }
        }
    }
    if let Some((k, names)) = group {
        out.push(format!("{k}: {}", names.join(" ")));
    }
    out
}

fn alone_with(marked: &str, globals: &[&str]) -> (String, Option<Completions>) {
    let (text, at) = split(marked);
    let m = model(&text);
    let navigation = Navigation {
        model: &m,
        registry: &REGISTRY,
        path: None,
        workspace: None,
    };
    let globals: Vec<String> = globals.iter().map(|g| (*g).to_owned()).collect();
    let found = navigation.completions_at(at, &globals);
    (text, found)
}

fn alone(marked: &str) -> Vec<String> {
    let (text, found) = alone_with(marked, &[]);
    full(&text, found)
}

fn alone_labels(marked: &str) -> Vec<String> {
    let (text, found) = alone_with(marked, &[]);
    labels(&text, found)
}

/// The completions at the cursor of the one file of `files` that has one,
/// where the workspace was built from `old` (the file's text at the last
/// pass) and the document is `marked`.
fn edited(files: &[(&str, &str)], path: &str, marked: &str) -> Vec<String> {
    let workspace: Workspace = ws(files, &[]);
    let (text, at) = split(marked);
    let m = model(&text);
    let navigation = Navigation {
        model: &m,
        registry: &REGISTRY,
        path: Some(Path::new(path)),
        workspace: Some(&workspace),
    };
    full(&text, navigation.completions_at(at, &[]))
}

/// As `edited`, for a document that is the file of the workspace.
fn in_workspace(files: &[(&str, &str)]) -> Vec<String> {
    let (path, marked) = files
        .iter()
        .find(|(_, t)| t.contains(CURSOR))
        .expect("a file has the cursor");
    let (clean, _) = split(marked);
    let rest: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| {
            if p == path {
                (*p, clean.as_str())
            } else {
                (*p, *t)
            }
        })
        .collect();
    edited(&rest, path, marked)
}

fn rows(table: &[(&str, &[&str])]) {
    for (marked, expected) in table {
        assert_eq!(alone(marked), *expected, "{marked:?}");
    }
}

fn label_rows(table: &[(&str, &[&str])]) {
    for (marked, expected) in table {
        assert_eq!(alone_labels(marked), *expected, "{marked:?}");
    }
}

// ---- Command words in one file (task 3) ----

#[test]
fn a_command_word_offers_the_procs_then_the_registry() {
    rows(&[
        (
            "proc strip {a b} {}\nstr§",
            &[
                "typed \"str\"",
                "strip Proc 0 proc ::strip {a b}",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
        // The edit replaces the typed part only, also inside a word.
        (
            "proc strip {a b} {}\nstr§ing",
            &[
                "typed \"str\"",
                "strip Proc 0 proc ::strip {a b}",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
        // Case matters.
        (
            "proc Strip {} {}\nstr§",
            &[
                "typed \"str\"",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
        // Nothing starts with it.
        ("zzz§", &["typed \"zzz\""]),
    ]);
}

#[test]
fn a_qualified_prefix_gets_qualified_names() {
    rows(&[
        (
            "proc strip {a b} {}\n::str§",
            &[
                "typed \"::str\"",
                "::strip Proc 0 proc ::strip {a b}",
                "::string Command 1 string option arg ?arg ...?",
            ],
        ),
        (
            "namespace eval ns {\n    proc f {} {}\n}\nns::§",
            &["typed \"ns::\"", "ns::f Proc 0 proc ::ns::f {}"],
        ),
    ]);
}

#[test]
fn a_command_word_after_an_open_bracket_completes() {
    rows(&[
        (
            "proc strip {a b} {}\nset x [str§",
            &[
                "typed \"str\"",
                "strip Proc 0 proc ::strip {a b}",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
        (
            "proc strip {a b} {}\nputs [string length [str§]]",
            &[
                "typed \"str\"",
                "strip Proc 0 proc ::strip {a b}",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
        // An unclosed body still has its commands.
        (
            "proc strip {a b} {}\nif {$x} {\n    str§\n",
            &[
                "typed \"str\"",
                "strip Proc 0 proc ::strip {a b}",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
    ]);
}

#[test]
fn a_proc_is_offered_under_the_name_that_runs_it() {
    rows(&[
        // In its namespace, the name as the namespace writes it.
        (
            "namespace eval ns {\n    proc fa {} {}\n    fa§\n}\n",
            &["typed \"fa\"", "fa Proc 0 proc ::ns::fa {}"],
        ),
        // A sub-namespace's proc, relative to the cursor's namespace.
        (
            "namespace eval ns {\n    namespace eval sub {\n        proc ha {} {}\n    }\n    su§\n}\n",
            &[
                "typed \"su\"",
                "sub::ha Proc 0 proc ::ns::sub::ha {}",
                "subst Command 1 subst ?-nobackslashes? ?-nocommands? ?-novariables? string",
            ],
        ),
        // A global proc runs from a namespace, by its plain name.
        (
            "proc gl {} {}\nnamespace eval ns {\n    g§\n}\n",
            &[
                "typed \"g\"",
                "gl Proc 0 proc ::gl {}",
                "gets Command 1 gets channelId ?varName?",
                "glob Command 1 glob ?switches? ?pattern ...?",
                "global Command 1 global ?varname ...?",
            ],
        ),
        // Another namespace's proc by its qualified name without `::`.
        (
            "namespace eval other {\n    proc ob {} {}\n}\nnamespace eval ns {\n    other::§\n}\n",
            &["typed \"other::\"", "other::ob Proc 0 proc ::other::ob {}"],
        ),
    ]);
}

#[test]
fn a_definition_script_offers_its_commands_first() {
    label_rows(&[
        (
            "oo::class create C {\n    me§\n}\n",
            &["typed \"me\"", "Command 0: method"],
        ),
        (
            "oo::define C {\n    superc§\n}\n",
            &["typed \"superc\"", "Command 0: superclass"],
        ),
        (
            "oo::class create C {}\noo::objdefine C {\n    me§\n}\n",
            &["typed \"me\"", "Command 0: method"],
        ),
        // The registry's own commands stay in reach, after them.
        (
            "oo::class create C {\n    pu§\n}\n",
            &["typed \"pu\"", "Command 1: puts"],
        ),
    ]);
}

#[test]
fn a_definition_command_is_no_command_at_the_top_level() {
    label_rows(&[
        ("meth§", &["typed \"meth\""]),
        ("proc f {} {\n    meth§\n}\n", &["typed \"meth\""]),
        ("oo::define::me§", &["typed \"oo::define::me\""]),
    ]);
}

#[test]
fn the_braced_script_of_an_unknown_command_completes_as_a_script() {
    rows(&[(
        "foreach_in_collection c [get_cells] {\n    str§\n}\n",
        &[
            "typed \"str\"",
            "string Command 1 string option arg ?arg ...?",
        ],
    )]);
}

#[test]
fn a_position_that_is_not_a_command_word_completes_to_nothing() {
    let none: &[&str] = &[];
    rows(&[
        ("# str§\n", none),
        ("puts {str§}\n", none),
        ("puts \"str§\"\n", none),
        ("set x {a str§}\n", none),
        (
            "puts \"a [str§]\"\n",
            &[
                "typed \"str\"",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
    ]);
}

// ---- Subcommands, options and keywords (task 4) ----

#[test]
fn an_ensemble_offers_its_subcommands() {
    rows(&[(
        "string len§",
        &["typed \"len\"", "length Subcommand 0 string length string"],
    )]);
    label_rows(&[
        (
            "string §",
            &[
                "typed \"\"",
                "Subcommand 0: bytelength cat compare equal first index is last length map match \
                 range repeat replace reverse tolower totitle toupper trim trimleft trimright \
                 wordend wordstart",
            ],
        ),
        ("string l§", &["typed \"l\"", "Subcommand 0: last length"]),
        (
            "info class §",
            &[
                "typed \"\"",
                "Subcommand 0: call constructor definition destructor filters forward instances \
                 methods methodtype mixins subclasses superclasses variables",
            ],
        ),
        ("dict w§", &["typed \"w\"", "Subcommand 0: with"]),
        (
            "set x [string §]",
            &[
                "typed \"\"",
                "Subcommand 0: bytelength cat compare equal first index is last length map match range repeat replace reverse tolower totitle toupper trim trimleft trimright wordend wordstart",
            ],
        ),
    ]);
}

#[test]
fn a_word_starting_with_a_dash_offers_the_options_not_given_yet() {
    label_rows(&[
        (
            "lsort -§",
            &[
                "typed \"-\"",
                "Option 0: -ascii -command -decreasing -dictionary -increasing -index -indices \
                 -integer -nocase -real -stride -unique",
            ],
        ),
        (
            "lsort -integer -§",
            &[
                "typed \"-\"",
                "Option 0: -ascii -command -decreasing -dictionary -increasing -index -indices \
                 -nocase -real -stride -unique",
            ],
        ),
        (
            "lsort -i§",
            &[
                "typed \"-i\"",
                "Option 0: -increasing -index -indices -integer",
            ],
        ),
        (
            "switch -§",
            &[
                "typed \"-\"",
                "Option 0: -exact -glob -indexvar -matchvar -nocase -regexp",
            ],
        ),
        // `switch` takes an option again and again.
        (
            "switch -glob -§",
            &[
                "typed \"-\"",
                "Option 0: -exact -glob -indexvar -matchvar -nocase -regexp",
            ],
        ),
    ]);
}

#[test]
fn an_option_position_without_a_dash_offers_the_argument_instead() {
    // The argument is a value: nothing to offer.
    rows(&[
        ("lsort §", &["typed \"\""]),
        ("lsort -command §", &["typed \"\""]),
        // A word that is a substitution is no word for options.
        ("lsort -integer $l§", &["typed \"l\""]),
    ]);
}

#[test]
fn if_and_try_offer_their_keywords() {
    rows(&[
        (
            "if {$a} {b} §",
            &["typed \"\"", "else Keyword 0 -", "elseif Keyword 0 -"],
        ),
        (
            "if {$a} {b} el§",
            &["typed \"el\"", "else Keyword 0 -", "elseif Keyword 0 -"],
        ),
        ("if {$a} §", &["typed \"\"", "then Keyword 0 -"]),
        (
            "try {b} §",
            &[
                "typed \"\"",
                "finally Keyword 0 -",
                "on Keyword 0 -",
                "trap Keyword 0 -",
            ],
        ),
        (
            "try {b} on error {e} {h} §",
            &[
                "typed \"\"",
                "finally Keyword 0 -",
                "on Keyword 0 -",
                "trap Keyword 0 -",
            ],
        ),
    ]);
}

// ---- Command words across the workspace (task 5) ----

const LIB: &str = "proc helper_fn {x {y 1}} {}\noo::class create Widget {}\n";
const SOURCES_LIB: &str = "source [file join [file dirname [info script]] lib.tcl]\n";

#[test]
fn a_command_word_offers_the_procs_and_classes_of_the_files_it_sees() {
    let main = format!("{SOURCES_LIB}hel§");
    assert_eq!(
        in_workspace(&[("/w/main.tcl", &main), ("/w/lib.tcl", LIB)]),
        [
            "typed \"hel\"",
            "helper_fn Proc 0 proc ::helper_fn {x {y 1}}"
        ]
    );
    let main = format!("{SOURCES_LIB}Wid§");
    assert_eq!(
        in_workspace(&[("/w/main.tcl", &main), ("/w/lib.tcl", LIB)]),
        ["typed \"Wid\"", "Widget Class 1 class ::Widget"]
    );
}

#[test]
fn the_document_is_read_as_it_is_now_not_as_the_last_pass_saw_it() {
    // The last pass saw `gone_fn`, the document no longer has it.
    let old = "proc gone_fn {} {}\nproc kept_fn {} {}\n";
    let files = [("/w/main.tcl", old)];
    assert_eq!(
        edited(&files, "/w/main.tcl", "proc kept_fn {} {}\ngo§"),
        ["typed \"go\""]
    );
    // The last pass saw no `fresh_fn`, the document has it.
    let files = [("/w/main.tcl", "")];
    assert_eq!(
        edited(&files, "/w/main.tcl", "proc fresh_fn {a} {}\nfre§"),
        ["typed \"fre\"", "fresh_fn Proc 0 proc ::fresh_fn {a}"]
    );
}

#[test]
fn the_procs_of_files_nothing_sources_come_last() {
    let main = format!("{SOURCES_LIB}zz§");
    let files = [
        ("/w/main.tcl", main.as_str()),
        ("/w/lib.tcl", "proc zz_seen {} {}\n"),
        ("/w/procs.tcl", "proc zz_unseen {a b} {}\n"),
    ];
    assert_eq!(
        in_workspace(&files),
        [
            "typed \"zz\"",
            "zz_seen Proc 0 proc ::zz_seen {}",
            "zz_unseen Proc 2 proc ::zz_unseen {a b}"
        ]
    );
}

#[test]
fn a_source_typed_since_the_last_pass_reaches_its_file() {
    // The last pass saw `main.tcl` empty: the procs of the file typed since
    // come first, as those of any file it sees.
    let files = [("/w/main.tcl", ""), ("/w/lib.tcl", LIB)];
    let main = format!("{SOURCES_LIB}hel§");
    assert_eq!(
        edited(&files, "/w/main.tcl", &main),
        [
            "typed \"hel\"",
            "helper_fn Proc 0 proc ::helper_fn {x {y 1}}"
        ]
    );
}

// ---- Variables (task 6) ----

#[test]
fn a_variable_substitution_offers_the_variables_in_reach() {
    rows(&[
        (
            "proc f {foo bar} {\n    set fob 1\n    puts $fo§\n}\n",
            &[
                "typed \"fo\"",
                "fob Variable 0 local",
                "foo Variable 0 parameter",
            ],
        ),
        // Not the other proc's.
        (
            "proc g {zz} {}\nproc f {foo} {\n    puts $§\n}\n",
            &["typed \"\"", "foo Variable 0 parameter"],
        ),
        // A name set anywhere in the body, before or after the cursor.
        (
            "proc f {} {\n    puts $§\n    set later 1\n}\n",
            &["typed \"\"", "later Variable 0 local"],
        ),
        // In an expression and a quoted word.
        (
            "proc f {foo} {\n    expr {$fo§ + 1}\n}\n",
            &["typed \"fo\"", "foo Variable 0 parameter"],
        ),
        (
            "proc f {foo} {\n    puts \"a $fo§\"\n}\n",
            &["typed \"fo\"", "foo Variable 0 parameter"],
        ),
        // After `${`, up to the closing brace.
        (
            "proc f {} {\n    set xa 1\n    puts ${x§\n}\n",
            &["typed \"x\"", "xa Variable 0 local"],
        ),
        // A linked variable.
        (
            "set gv 1\nproc f {} {\n    global gv\n    puts $g§\n}\n",
            &["typed \"g\"", "gv Variable 0 linked by global"],
        ),
    ]);
}

#[test]
fn the_name_being_typed_does_not_offer_itself() {
    rows(&[
        ("proc f {} {\n    set fo§\n}\n", &["typed \"fo\""]),
        ("proc f {} {\n    puts $fo§\n}\n", &["typed \"fo\""]),
        (
            "proc f {} {\n    set fox 1\n    set fo§\n}\n",
            &["typed \"fo\"", "fox Variable 0 local"],
        ),
    ]);
}

#[test]
fn a_variable_name_word_offers_variables() {
    rows(&[
        (
            "proc f {cnt} {\n    incr §\n}\n",
            &["typed \"\"", "cnt Variable 0 parameter"],
        ),
        (
            "proc f {cnt} {\n    set x 1\n    unset §\n}\n",
            &[
                "typed \"\"",
                "cnt Variable 0 parameter",
                "x Variable 0 local",
            ],
        ),
        (
            "proc f {cnt} {\n    if {[info exists c§]} {}\n}\n",
            &["typed \"c\"", "cnt Variable 0 parameter"],
        ),
        // The value of `set` is no variable word.
        ("proc f {cnt} {\n    set x c§\n}\n", &["typed \"c\""]),
    ]);
}

#[test]
fn global_and_variable_words_offer_global_and_namespace_variables() {
    rows(&[
        (
            "set gx 1\nproc f {lx} {\n    global §\n}\n",
            &["typed \"\"", "gx Variable 1 global variable"],
        ),
        (
            "namespace eval ns {\n    variable nsv 1\n    proc f {} {\n        variable §\n    }\n}\n",
            &["typed \"\"", "nsv Variable 1 namespace variable"],
        ),
    ]);
}

#[test]
fn the_top_level_offers_the_global_variables() {
    rows(&[
        (
            "set gv 1\nputs $g§\n",
            &["typed \"g\"", "gv Variable 1 global variable"],
        ),
        // `foreach_in_collection` sets its loop variable.
        (
            "foreach_in_collection c [get_cells] {\n    puts $§\n}\n",
            &["typed \"\"", "c Variable 1 global variable"],
        ),
        (
            "namespace eval ns {\n    variable v 1\n    puts $§\n}\nset gv 1\n",
            &[
                "typed \"\"",
                "gv Variable 1 global variable",
                "v Variable 1 namespace variable",
            ],
        ),
        (
            "set ::gv 1\nnamespace eval ns {\n    variable v 1\n}\nputs $::§\n",
            &[
                "typed \"::\"",
                "::gv Variable 1 global variable",
                "::ns::v Variable 1 namespace variable",
            ],
        ),
    ]);
}

#[test]
fn the_globals_the_caller_passes_come_after_the_files_own() {
    let (text, found) = alone_with(
        "set tcl_mine 1\nputs $tcl§",
        &["tcl_version", "tcl_platform"],
    );
    assert_eq!(
        full(&text, found),
        [
            "typed \"tcl\"",
            "tcl_mine Variable 1 global variable",
            "tcl_platform Variable 2 global variable",
            "tcl_version Variable 2 global variable",
        ]
    );
}

#[test]
fn a_script_that_runs_somewhere_unseen_offers_no_variable() {
    rows(&[(
        "proc f {foo} {\n    uplevel 1 {\n        puts $fo§\n    }\n}\n",
        &["typed \"fo\""],
    )]);
}

#[test]
fn a_method_offers_the_variables_its_class_declares() {
    rows(&[(
        "oo::class create C {\n    variable count\n    method m {arg} {\n        puts $§\n    }\n}\n",
        &[
            "typed \"\"",
            "arg Variable 0 parameter",
            "count Variable 0 class variable of ::C",
        ],
    )]);
}

#[test]
fn a_sourced_file_gives_its_global_and_namespace_variables() {
    let main = format!("{SOURCES_LIB}puts $sh§");
    assert_eq!(
        in_workspace(&[("/w/main.tcl", &main), ("/w/lib.tcl", "set shared 1\n"),]),
        ["typed \"sh\"", "shared Variable 1 global variable"]
    );
    let main = format!("{SOURCES_LIB}namespace eval ns {{\n    puts $n§\n}}\n");
    assert_eq!(
        in_workspace(&[
            ("/w/main.tcl", &main),
            ("/w/lib.tcl", "namespace eval ns { variable nsv 1 }\n"),
        ]),
        ["typed \"n\"", "nsv Variable 1 namespace variable"]
    );
}

// ---- Methods (task 7) ----

const CLASSES: &str = "oo::class create B {\n    method base {} {}\n    method Priv {} {}\n}\n\
oo::class create C {\n    superclass B\n    method run {a} {}\n    method Hidden {} {}\n    method run2 {} {}\n    unexport run2\n";

#[test]
fn my_offers_every_method_of_the_class_order() {
    let src = format!("{CLASSES}    method go {{}} {{\n        my §\n    }}\n}}\n");
    assert_eq!(
        alone_labels(&src),
        [
            "typed \"\"",
            "Method 0: Hidden go run run2",
            "Method 1: Priv base",
            "Method 2: destroy eval unknown variable varname",
        ]
    );
}

#[test]
fn my_in_a_proc_offers_nothing() {
    rows(&[("proc f {} {\n    my §\n}\n", &["typed \"\""])]);
}

#[test]
fn an_object_offers_its_exported_methods() {
    let src = format!("{CLASSES}}}\nset o [C new]\n$o §\n");
    assert_eq!(
        alone_labels(&src),
        [
            "typed \"\"",
            "Method 0: run",
            "Method 1: base",
            "Method 2: destroy",
        ]
    );
    let src = format!("{CLASSES}}}\nC create obj\nobj r§\n");
    assert_eq!(
        alone(&src),
        ["typed \"r\"", "run Method 0 ::C method run {a}"]
    );
}

#[test]
fn a_class_name_offers_create_new_and_destroy() {
    rows(&[(
        "oo::class create C {}\nC §\n",
        &[
            "typed \"\"",
            "create Constructor 0 ::C create name ?arg ...?",
            "destroy Method 0 ::C destroy",
            "new Constructor 0 ::C new ?arg ...?",
        ],
    )]);
}

#[test]
fn a_class_of_a_sourced_file_gives_its_methods() {
    let main = format!("{SOURCES_LIB}set o [Widget new]\n$o §\n");
    let lib = "oo::class create Widget {\n    method draw {} {}\n}\n";
    assert_eq!(
        in_workspace(&[("/w/main.tcl", &main), ("/w/lib.tcl", lib)]),
        [
            "typed \"\"",
            "draw Method 0 ::Widget method draw {}",
            "destroy Method 2 ::oo::object method destroy",
        ]
    );
}

#[test]
fn an_object_whose_class_is_unknown_offers_nothing() {
    rows(&[("set o [Unknown new]\n$o §\n", &["typed \"\""])]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    /// No text, and no offset in it, makes completion panic; the typed part
    /// ends at the offset and every item starts with it, in rank order.
    #[test]
    fn never_panics(src in common::TCL_SOURCE) {
        let model = model(&src);
        let navigation = Navigation {
            model: &model,
            registry: &REGISTRY,
            path: None,
            workspace: None,
        };
        let globals = ["tcl_version".to_owned()];
        for at in 0..=src.len() {
            let offset = TextSize::try_from(at).unwrap();
            if let Some(found) = navigation.completions_at(offset, &globals) {
                prop_assert_eq!(found.range.end(), offset);
                let typed = &src[usize::from(found.range.start())..at];
                let mut last = (0, String::new());
                for item in &found.items {
                    prop_assert!(item.label.starts_with(typed));
                    prop_assert!((item.rank, item.label.clone()) >= last);
                    last = (item.rank, item.label.clone());
                }
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(16))]
    /// The same in a workspace of files that source and require each other.
    #[test]
    fn never_panics_in_a_workspace(a in common::token_soup(), b in common::token_soup()) {
        let a = format!("source [info script]\nsource b.tcl\npackage require b\n{a}");
        let b = format!("source /w/a.tcl\npackage ifneeded b 1.0 [list source [file join $dir b.tcl]]\n{b}");
        let files = [("/w/a.tcl", a.as_str()), ("/w/b.tcl", b.as_str())];
        let workspace = ws(&files, &["/w"]);
        for (file, src) in files {
            let model = model(src);
            let navigation = Navigation {
                model: &model,
                registry: &REGISTRY,
                path: Some(Path::new(file)),
                workspace: Some(&workspace),
            };
            for at in 0..=src.len() {
                std::hint::black_box(navigation.completions_at(TextSize::try_from(at).unwrap(), &[]));
            }
        }
    }
}

#[test]
fn tcls_globals_are_offered_where_a_global_is_in_reach_and_qualified_after_colons() {
    let cases: &[(&str, &[&str])] = &[
        // In a proc a global is no name without a link or a qualified name.
        ("proc f {} {\n    puts $§\n}\n", &["typed \"\""]),
        (
            "proc f {} {\n    puts $::e§\n}\n",
            &["typed \"::e\"", "::env Variable 2 global variable"],
        ),
        (
            "proc f {} {\n    global e§\n}\n",
            &["typed \"e\"", "env Variable 2 global variable"],
        ),
        // `variable` words are the namespace's.
        (
            "namespace eval ns {\n    proc f {} {\n        variable §\n    }\n}\n",
            &["typed \"\""],
        ),
        (
            "puts $e§\n",
            &["typed \"e\"", "env Variable 2 global variable"],
        ),
    ];
    for (marked, expected) in cases {
        let (text, found) = alone_with(marked, &["env"]);
        assert_eq!(full(&text, found), *expected, "{marked:?}");
    }
}

#[test]
fn an_empty_proc_body_names_procs_from_the_namespace_of_the_proc() {
    // tclsh 8.6: `[g]` inside `::ns::h` runs `::ns::g`, not the global `g`.
    let src = "namespace eval ns {proc g {} {}}\nproc g {} {}\nproc ::ns::h {} {§}\n";
    let rows: Vec<String> = alone(src)
        .into_iter()
        .filter(|r| r.contains(" g ") || r.contains("g Proc"))
        .collect();
    assert_eq!(rows, ["::g Proc 0 proc ::g {}", "g Proc 0 proc ::ns::g {}"]);
    // The same from a proc defined in the namespace.
    let src = "namespace eval ns {proc g {} {}\nproc h {} {§}}\n";
    let rows: Vec<String> = alone(src)
        .into_iter()
        .filter(|r| r.contains("g Proc"))
        .collect();
    assert_eq!(rows, ["g Proc 0 proc ::ns::g {}"]);
}

#[test]
fn an_arm_that_never_runs_completes_as_if_it_ran() {
    rows(&[
        (
            "proc strip {a b} {}\nif 0 {\n    stri§\n}\n",
            &[
                "typed \"stri\"",
                "strip Proc 0 proc ::strip {a b}",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
        (
            "proc p {} {\n    set value 1\n    if 1 {} else {puts $va§}\n}\n",
            &["typed \"va\"", "value Variable 0 local"],
        ),
        // An arm that doesn't parse.
        (
            "if 0 {\n    proc strip {} {}\n    set x \"a\"b\n    stri§\n}\n",
            &[
                "typed \"stri\"",
                "strip Proc 0 proc ::strip {}",
                "string Command 1 string option arg ?arg ...?",
            ],
        ),
    ]);
}

// ---- Names that had none ----

#[test]
fn a_variable_in_an_array_index_completes() {
    rows(&[
        (
            "set key 1\nputs $x($k§)\n",
            &["typed \"k\"", "key Variable 1 global variable"],
        ),
        (
            "set key 1\nputs $x($§)\n",
            &["typed \"\"", "key Variable 1 global variable"],
        ),
        (
            "set key 1\nputs $x(a,$§)\n",
            &["typed \"\"", "key Variable 1 global variable"],
        ),
    ]);
}

/// The labels of kind `kind` at the cursor.
fn of_kind(marked: &str, kind: CompletionKind) -> Vec<String> {
    let (_, completions) = alone_with(marked, &["env"]);
    completions
        .into_iter()
        .flat_map(|c| c.items)
        .filter(|i| i.kind == kind)
        .map(|i| i.label)
        .collect()
}

#[test]
fn variable_in_a_method_offers_the_classs_variables() {
    let class = "set global_one 1\noo::class create C {\n    variable count items\n    method m {} {\n        variable §\n    }\n}\n";
    assert_eq!(of_kind(class, CompletionKind::Variable), ["count", "items"]);
}

#[test]
fn self_offers_its_subcommands_and_the_exported_methods() {
    let class = |body: &str| {
        format!(
            "oo::class create C {{\n    method run {{}} {{\n        {body}\n    }}\n    method Hidden {{}} {{}}\n}}\n"
        )
    };
    assert_eq!(
        of_kind(&class("self §"), CompletionKind::Subcommand),
        [
            "call",
            "caller",
            "class",
            "filter",
            "method",
            "namespace",
            "next",
            "object",
            "target"
        ]
    );
    assert_eq!(
        of_kind(&class("[self] §"), CompletionKind::Method),
        ["run", "destroy"]
    );
    // Outside a method there is no `self`.
    assert_eq!(
        of_kind("self §", CompletionKind::Subcommand),
        Vec::<String>::new()
    );
}

#[test]
fn an_object_offers_the_methods_an_objdefine_gave_it() {
    let text = "oo::class create C {\n    method shared {} {}\n}\nC create o\noo::objdefine o {\n    method own {} {}\n    method Hidden {} {}\n}\no §";
    assert_eq!(
        of_kind(text, CompletionKind::Method),
        ["own", "shared", "destroy"]
    );
}

#[test]
fn the_other_name_of_upvar_0_is_a_global() {
    let proc =
        |line: &str| format!("set total 1\nproc p {{}} {{\n    set local 1\n    {line}\n}}\n");
    assert_eq!(
        of_kind(&proc("upvar #0 §"), CompletionKind::Variable),
        ["total", "env"]
    );
    assert_eq!(
        of_kind(&proc("upvar #0 total a tot§"), CompletionKind::Variable),
        ["total"]
    );
    // The caller's variables are not known.
    assert_eq!(
        of_kind(&proc("upvar 1 §"), CompletionKind::Variable),
        Vec::<String>::new()
    );
}

// ---- Packages and paths ----

const TREE: &[(&str, &str)] = &[
    ("/w/main.tcl", ""),
    ("/w/lib/helper.tcl", "proc helper_fn {} {}\n"),
    ("/w/lib/deep/x.tcl", ""),
    ("/w/with space.tcl", ""),
    ("/w/notes.txt", ""),
    (
        "/w/pkg/pkgIndex.tcl",
        "package ifneeded mine 1.0 [list source [file join $dir mine.tcl]]\n",
    ),
    (
        "/w/pkg/mine.tcl",
        "package provide mine 1.0\nproc mine_fn {} {}\n",
    ),
];

/// The labels of kind `kind` for `main` typed into `/w/main.tcl` since the
/// last pass.
fn typed_in_tree(main: &str, kind: CompletionKind) -> Vec<String> {
    let (text, at) = split(main);
    let workspace = ws(TREE, &[]);
    let m = model(&text);
    let navigation = Navigation {
        model: &m,
        registry: &REGISTRY,
        path: Some(Path::new("/w/main.tcl")),
        workspace: Some(&workspace),
    };
    navigation
        .completions_at(at, &[])
        .into_iter()
        .flat_map(|c| c.items)
        .filter(|i| i.kind == kind)
        .map(|i| i.label)
        .collect()
}

#[test]
fn source_completes_the_workspaces_own_files_one_segment_at_a_time() {
    for typed in ["source §", "source -encoding utf-8 §"] {
        assert_eq!(
            typed_in_tree(typed, CompletionKind::Folder),
            ["lib/", "pkg/"]
        );
        assert_eq!(
            typed_in_tree(typed, CompletionKind::File),
            Vec::<String>::new()
        );
    }
    assert_eq!(
        typed_in_tree("source lib/§", CompletionKind::File),
        ["lib/helper.tcl"]
    );
    assert_eq!(
        typed_in_tree("source lib/§", CompletionKind::Folder),
        ["lib/deep/"]
    );
    let joined = "source [file join [file dirname [info script]] lib §]";
    assert_eq!(typed_in_tree(joined, CompletionKind::File), ["helper.tcl"]);
    // Nothing for a join from somewhere else.
    assert_eq!(
        typed_in_tree("file join $dir §", CompletionKind::File),
        Vec::<String>::new()
    );
}

#[test]
fn package_require_completes_known_packages() {
    let offered = typed_in_tree("package require §", CompletionKind::Package);
    for name in ["mine", "Tcl", "msgcat"] {
        assert!(offered.iter().any(|p| p == name), "{name}: {offered:?}");
    }
    assert_eq!(
        typed_in_tree("package require -exact mi§", CompletionKind::Package),
        ["mine"]
    );
}

#[test]
fn what_was_typed_since_the_last_pass_is_seen() {
    assert_eq!(
        typed_in_tree("source lib/helper.tcl\nhelper§", CompletionKind::Proc),
        ["helper_fn"]
    );
    let (text, at) = split("package require mine\nmine_§");
    let workspace = ws(TREE, &[]);
    let m = model(&text);
    let navigation = Navigation {
        model: &m,
        registry: &REGISTRY,
        path: Some(Path::new("/w/main.tcl")),
        workspace: Some(&workspace),
    };
    let items = navigation.completions_at(at, &[]).unwrap().items;
    assert_eq!(items.iter().map(|i| i.rank).collect::<Vec<_>>(), [0]);
}
