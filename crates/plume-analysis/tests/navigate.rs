//! What a word names, what a document's outline holds, and the workspace's
//! proc symbols. A row marks the cursor with `§`; the marker is removed
//! from the text before the file is analyzed.
//!
//! Every row that depends on how Tcl looks a command up was checked
//! against tclsh 8.6 (a call runs the proc of its own namespace, else the
//! global one).

mod common;

use std::path::{Path, PathBuf};

use common::{REGISTRY, model, ws};
use plume_analysis::testing::{MemoryHost, tables_built};
use plume_analysis::{
    ClassInfo, MemberKind, MethodTarget, Named, Navigation, Outline, OutlineKind, Owner, Referent,
    Site, SummaryCache, VariableInfo, VariableKind, Workspace, WorkspaceOptions, outline,
    parse_source,
};
use plume_syntax::{TextRange, TextSize};
use proptest::prelude::*;

const CURSOR: char = '§';

/// `text` without the cursor, and where the cursor was.
fn split(text: &str) -> (String, TextSize) {
    let at = text.find(CURSOR).expect("a row has a cursor");
    let mut clean = text.to_owned();
    clean.remove(at);
    (clean, TextSize::try_from(at).unwrap())
}

/// The 1-based line of `offset` in `text`.
fn line(text: &str, offset: TextSize) -> usize {
    text[..usize::from(offset)].matches('\n').count() + 1
}

fn slice(text: &str, range: TextRange) -> &str {
    &text[usize::from(range.start())..usize::from(range.end())]
}

/// A site as `path:line:text`, `-` for the file navigated; `texts` are the
/// files' texts by path.
fn site(here: &str, texts: &[(String, String)], site: &Site) -> String {
    match &site.path {
        None => format!(
            "-:{}:{}",
            line(here, site.range.start()),
            slice(here, site.range)
        ),
        Some(path) => {
            let text = texts
                .iter()
                .find(|(p, _)| Path::new(p) == path)
                .map_or("", |(_, t)| t.as_str());
            format!(
                "{}:{}:{}",
                path.display(),
                line(text, site.range.start()),
                slice(text, site.range)
            )
        }
    }
}

fn paths(list: &[PathBuf]) -> String {
    list.iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The first word of a member's line.
fn member_kind(kind: MemberKind) -> &'static str {
    match kind {
        MemberKind::Constructor => "constructor",
        MemberKind::Method => "method",
        MemberKind::Forward => "forward",
    }
}

/// The `var` line.
fn variable_line(v: &VariableInfo) -> String {
    let owner = |o: &Owner| match o {
        Owner::Proc(name) => format!("proc {name}"),
        Owner::Method { class, method } => format!(
            "method {} of {}",
            method.as_deref().unwrap_or("?"),
            class.as_deref().unwrap_or("?")
        ),
        Owner::Lambda => "lambda".to_owned(),
    };
    let kind = match &v.kind {
        VariableKind::Local { owner: o } => format!("local of {}", owner(o)),
        VariableKind::Param { owner: o, default } => format!(
            "param of {} default={}",
            owner(o),
            default.as_deref().unwrap_or("-")
        ),
        VariableKind::Linked { by, target, .. } => {
            format!("linked by {by} to {}", target.as_deref().unwrap_or("?"))
        }
        VariableKind::Global => "global".to_owned(),
        VariableKind::Class { class } => format!("class variable of {class}"),
    };
    format!("var {} {kind}", v.name)
}

/// The lines of a class: its name, what it inherits, its members and its doc.
fn class_lines(c: &ClassInfo, out: &mut Vec<String>) {
    out.push(format!("class {}", c.name));
    if !c.superclasses.is_empty() {
        out.push(format!("superclass {}", c.superclasses.join(" ")));
    }
    if !c.mixins.is_empty() {
        out.push(format!("mixin {}", c.mixins.join(" ")));
    }
    for m in &c.members {
        let kind = member_kind(m.kind);
        out.push(format!(
            "{kind} {}({})",
            m.name,
            m.params.as_deref().unwrap_or("?")
        ));
    }
    if let Some(doc) = &c.doc {
        out.push(format!("doc {doc:?}"));
    }
}

/// One line for each definition a method call may run.
fn method_lines(methods: &[MethodTarget], out: &mut Vec<String>) {
    for m in methods {
        let doc = m
            .doc
            .as_ref()
            .map(|d| format!(" doc={d:?}"))
            .unwrap_or_default();
        let kind = member_kind(m.member.kind);
        out.push(format!(
            "{kind} {}::{}({}){doc}",
            m.class,
            m.member.name,
            m.member.params.as_deref().unwrap_or("?")
        ));
    }
}

/// What the word names, one line per fact: the word, then one line for each
/// proc, signature, file or package, then the sites it leads to.
fn show(here: &str, texts: &[(String, String)], named: Option<Named>) -> Vec<String> {
    let Some(named) = named else {
        return Vec::new();
    };
    let mut out = vec![format!("word {}", slice(here, named.range))];
    match &named.referent {
        Referent::Procs(procs) => {
            for p in procs {
                let doc = p
                    .doc
                    .as_ref()
                    .map(|d| format!(" doc={d:?}"))
                    .unwrap_or_default();
                out.push(format!(
                    "proc {}({}){doc}",
                    p.qualified,
                    p.params.as_deref().unwrap_or("?")
                ));
            }
        }
        Referent::Signature {
            path,
            synopsis,
            summary,
        } => out.push(format!(
            "sig {} | {} | {}",
            path.join(" "),
            synopsis.as_deref().unwrap_or("-"),
            summary.as_deref().unwrap_or("-")
        )),
        Referent::Source(files) => out.push(format!("source {}", paths(files))),
        Referent::Package {
            name,
            versions,
            files,
        } => {
            let versions: Vec<String> = versions
                .iter()
                .map(|(v, index)| format!("{v}@{}", index.display()))
                .collect();
            out.push(format!(
                "package {name} [{}] files {}",
                versions.join(" "),
                paths(files)
            ));
        }
        Referent::Variable(v) => out.push(variable_line(v)),
        Referent::Class(c) => class_lines(c, &mut out),
        Referent::Methods(methods) => method_lines(methods, &mut out),
    }
    for s in named.sites() {
        out.push(format!("-> {}", site(here, texts, &s)));
    }
    out
}

/// What the word at the cursor of `marked` names in a file of no workspace.
fn alone(marked: &str) -> Vec<String> {
    let (text, at) = split(marked);
    let parsed = parse_source(&text, &REGISTRY);
    let model = plume_analysis::analyze(&parsed, &REGISTRY);
    let navigation = Navigation {
        model: &model,
        registry: &REGISTRY,
        path: None,
        workspace: None,
    };
    show(&text, &[], navigation.named_at(at))
}

/// What the word at the cursor names, in the one file of `files` that has
/// one; the others are as they are.
fn in_workspace(files: &[(&str, &str)], package_paths: &[&str]) -> Vec<String> {
    let (path, marked) = files
        .iter()
        .find(|(_, text)| text.contains(CURSOR))
        .expect("a file has the cursor");
    let (here, at) = split(marked);
    let clean: Vec<(String, String)> = files
        .iter()
        .map(|(p, t)| {
            (
                (*p).to_owned(),
                if p == path {
                    here.clone()
                } else {
                    (*t).to_owned()
                },
            )
        })
        .collect();
    let borrowed: Vec<(&str, &str)> = clean
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let workspace = ws(&borrowed, package_paths);
    let model = model(&here);
    let navigation = Navigation {
        model: &model,
        registry: &REGISTRY,
        path: Some(Path::new(path)),
        workspace: Some(&workspace),
    };
    show(&here, &clean, navigation.named_at(at))
}

fn rows(rows: &[(&str, &[&str])]) {
    for (marked, expected) in rows {
        assert_eq!(alone(marked), *expected, "{marked:?}");
    }
}

const LENGTH: &str =
    "sig string length | string length string | Return the number of characters in a string";

#[test]
fn a_call_names_the_procs_its_namespace_runs() {
    rows(&[
        // Inside the namespace, the namespace's own proc.
        (
            "namespace eval ns {\n    proc helper {a {b 1} args} {}\n    §helper 1\n}\n",
            &[
                "word helper",
                "proc ::ns::helper(a {b 1} args)",
                "-> -:2:helper",
            ],
        ),
        // Qualified from outside.
        (
            "namespace eval ns {\n    proc helper {} {}\n}\nns::he§lper\n",
            &["word ns::helper", "proc ::ns::helper()", "-> -:2:helper"],
        ),
        (
            "namespace eval ns {\n    proc helper {} {}\n}\n§::ns::helper\n",
            &["word ::ns::helper", "proc ::ns::helper()", "-> -:2:helper"],
        ),
        // A relative name outside the namespace finds the global proc only.
        (
            "namespace eval ns {\n    proc helper {} {}\n}\n§helper\n",
            &[],
        ),
        (
            "proc helper {} {}\nnamespace eval ns {\n    §helper\n}\n",
            &["word helper", "proc ::helper()", "-> -:1:helper"],
        ),
        // The namespace's proc wins over the global one.
        (
            "proc helper {} {}\nnamespace eval ns {\n    proc helper {x} {}\n    §helper 1\n}\n",
            &["word helper", "proc ::ns::helper(x)", "-> -:3:helper"],
        ),
    ]);
}

#[test]
fn a_call_that_may_run_several_definitions_names_them_all() {
    rows(&[
        (
            "proc f {a} {}\nif {1} {\n    proc f {a b} {}\n}\n§f 1\n",
            &[
                "word f",
                "proc ::f(a)",
                "proc ::f(a b)",
                "-> -:1:f",
                "-> -:3:f",
            ],
        ),
        // The parameter list is left out when plume can't read it.
        (
            "proc g $params {}\n§g 1\n",
            &["word g", "proc ::g(?)", "-> -:1:g"],
        ),
        // A proc in an `if` body at the top level and one in a proc.
        (
            "if {1} {\n    proc cond {} {}\n}\nproc outer {} {\n    proc inner {} {}\n}\n§cond\ninner\n",
            &["word cond", "proc ::cond()", "-> -:2:cond"],
        ),
        (
            "proc outer {} {\n    proc inner {} {}\n}\n§inner\n",
            &["word inner", "proc ::inner()", "-> -:2:inner"],
        ),
    ]);
}

#[test]
fn a_proc_carries_its_doc_comment() {
    rows(&[(
        "# Adds two numbers.\n# Slowly.\nproc add {a b} {}\n§add 1 2\n",
        &[
            "word add",
            "proc ::add(a b) doc=\"Adds two numbers.\\nSlowly.\"",
            "-> -:3:add",
        ],
    )]);
}

#[test]
fn the_name_word_of_a_proc_names_the_proc() {
    rows(&[
        (
            "proc he§lper {x} {}\n",
            &["word helper", "proc ::helper(x)", "-> -:1:helper"],
        ),
        (
            "namespace eval ns {\n    proc §helper {} {}\n}\n",
            &["word helper", "proc ::ns::helper()", "-> -:2:helper"],
        ),
        // The `proc` word is the bundled command.
        (
            "§proc helper {x} {}\n",
            &[
                "word proc",
                "sig proc | proc name args body | Create a Tcl procedure",
            ],
        ),
    ]);
}

#[test]
fn a_bundled_command_names_its_signature() {
    rows(&[
        (
            "§puts hi\n",
            &[
                "word puts",
                "sig puts | puts ?-nonewline? ?channelId? string | Write to a channel",
            ],
        ),
        // The deepest signature the call's subcommands name, over either word.
        ("§string len $s\n", &["word string", LENGTH]),
        ("string l§en $s\n", &["word len", LENGTH]),
        ("::§string length $s\n", &["word ::string", LENGTH]),
        (
            "§string\n",
            &[
                "word string",
                "sig string | string option arg ?arg ...? | Manipulate strings",
            ],
        ),
        // An argument, a number and a comment name nothing.
        ("puts §hi\n", &[]),
        ("set x §1\n", &[]),
        ("# §puts hi\n", &[]),
    ]);
}

#[test]
fn a_bundled_command_is_named_where_a_proc_of_another_namespace_has_its_tail() {
    // Tcl runs the global `puts`: the file's `a::puts` is another command.
    let puts = "sig puts | puts ?-nonewline? ?channelId? string | Write to a channel";
    rows(&[
        ("proc a::puts {} {}\n§puts hi\n", &["word puts", puts]),
        ("proc a::puts {} {}\n§::puts hi\n", &["word ::puts", puts]),
        (
            "namespace eval b {\n    proc puts {} {}\n}\nnamespace eval c {\n    §puts\n}\n",
            &["word puts", puts],
        ),
        // The proc of the namespace itself still wins.
        (
            "namespace eval b {\n    proc puts {} {}\n    §puts\n}\n",
            &["word puts", "proc ::b::puts()", "-> -:2:puts"],
        ),
    ]);
}

#[test]
fn an_unknown_or_computed_command_names_nothing() {
    rows(&[
        ("§frobnicate 1\n", &[]),
        // A computed command word is a variable word: the variable.
        (
            "set cmd puts\n§$cmd hi\n",
            &["word $cmd", "var ::cmd global", "-> -:1:cmd"],
        ),
        ("§{*}$cmd hi\n", &[]),
        (
            "[§list a] b\n",
            &["word list", "sig list | list ?arg arg ...? | Create a list"],
        ),
        ("set x\n§\n", &[]),
    ]);
}

#[test]
fn a_command_in_a_script_of_an_unknown_command_names_what_it_runs() {
    rows(&[
        (
            "proc helper {x} {}\nforeach_in_collection c $cells {\n    §helper $c\n}\n",
            &["word helper", "proc ::helper(x)", "-> -:1:helper"],
        ),
        (
            "foreach_in_collection c $cells {\n    §puts $c\n}\n",
            &[
                "word puts",
                "sig puts | puts ?-nonewline? ?channelId? string | Write to a channel",
            ],
        ),
        // Looked up in the namespace of the command that holds the word.
        (
            "namespace eval ns {\n    proc helper {} {}\n    foreach_in_collection c $cells {\n        §helper\n    }\n}\n",
            &["word helper", "proc ::ns::helper()", "-> -:2:helper"],
        ),
        // Only word 0 is a command: a subcommand word names nothing.
        (
            "foreach_in_collection c $cells {\n    string §len $c\n}\n",
            &[],
        ),
    ]);
}

#[test]
fn the_deepest_signature_of_a_command_in_a_script_is_not_followed() {
    // Inside an unknown command's script the command's own signature is
    // shown, without a subcommand.
    assert_eq!(
        alone("foreach_in_collection c $cells {\n    §string len $c\n}\n"),
        [
            "word string",
            "sig string | string option arg ?arg ...? | Manipulate strings",
        ]
    );
}

// --- variables ---------------------------------------------------------

#[test]
fn a_parameter_names_itself_with_its_default() {
    rows(&[
        (
            "proc f {a {b 1}} {\n    puts $§b\n}\n",
            &["word $b", "var b param of proc ::f default=1", "-> -:1:b"],
        ),
        (
            "proc f {§a} {}\n",
            &["word a", "var a param of proc ::f default=-", "-> -:1:a"],
        ),
        // Another parameter and a write of one don't change what `b` is.
        (
            "proc f {a b} {\n    set a 1\n    puts $a$§b\n}\n",
            &["word $b", "var b param of proc ::f default=-", "-> -:1:b"],
        ),
        // A parameter of a method and of a lambda.
        (
            "oo::class create C {\n    method m {x} {\n        puts $§x\n    }\n}\n",
            &[
                "word $x",
                "var x param of method m of ::C default=-",
                "-> -:2:x",
            ],
        ),
        (
            "apply {{x {y 2}} {\n    puts $§y\n}} 1\n",
            &["word $y", "var y param of lambda default=2", "-> -:1:y"],
        ),
    ]);
}

#[test]
fn a_local_names_every_write_of_it_in_source_order() {
    rows(&[
        (
            "proc f {} {\n    set acc {}\n    foreach x {a b} {\n        lappend acc $x\n    }\n    puts $§acc\n}\n",
            &[
                "word $acc",
                "var acc local of proc ::f",
                "-> -:2:acc",
                "-> -:4:acc",
            ],
        ),
        // The element of a `foreach` list, and the match variables of `regexp`.
        (
            "proc f {l} {\n    foreach {k v} $l {\n        puts $§k\n    }\n}\n",
            &["word $k", "var k local of proc ::f", "-> -:2:k"],
        ),
        (
            "proc f {s} {\n    regexp {(a)} $s all m1\n    puts $§m1\n}\n",
            &["word $m1", "var m1 local of proc ::f", "-> -:2:m1"],
        ),
        // Over the name word of a command.
        (
            "proc f {} {\n    set §y 1\n    incr y\n}\n",
            &["word y", "var y local of proc ::f", "-> -:2:y", "-> -:3:y"],
        ),
        // An array element names the array.
        (
            "proc f {} {\n    set a(1) x\n    puts $§a(1)\n}\n",
            &["word $a(1)", "var a local of proc ::f", "-> -:2:a(1)"],
        ),
        // A method's local and a lambda's.
        (
            "oo::class create C {\n    method m {} {\n        set t 1\n        puts $§t\n    }\n}\n",
            &["word $t", "var t local of method m of ::C", "-> -:3:t"],
        ),
    ]);
}

#[test]
fn a_local_with_no_write_gives_its_possible_writes() {
    rows(&[
        (
            "proc f {} {\n    redirect -variable rpt {puts hi}\n    puts $§rpt\n}\n",
            &["word $rpt", "var rpt local of proc ::f", "-> -:2:rpt"],
        ),
        // A definite write wins over a possible one.
        (
            "proc f {} {\n    frob v\n    set v 1\n    puts $§v\n}\n",
            &["word $v", "var v local of proc ::f", "-> -:3:v"],
        ),
        // A local nothing sets has a name and no place.
        (
            "proc f {} {\n    puts $§nothing\n}\n",
            &["word $nothing", "var nothing local of proc ::f"],
        ),
    ]);
}

#[test]
fn a_word_in_the_body_of_an_unknown_command_names_the_variable() {
    rows(&[
        (
            "proc f {} {\n    foreach_in_collection c $cells {\n        puts $§c\n        set y $c\n    }\n}\n",
            &["word $c", "var c local of proc ::f", "-> -:2:c"],
        ),
        (
            "proc f {} {\n    foreach_in_collection c $cells {\n        puts $c\n        set §y $c\n    }\n}\n",
            &["word y", "var y local of proc ::f", "-> -:4:y"],
        ),
        // At the top level these are globals; the bare word is no place.
        (
            "foreach_in_collection c $cells {\n    puts $§c\n    set y $c\n}\n",
            &["word $c", "var ::c global"],
        ),
        (
            "foreach_in_collection c $cells {\n    set §y $c\n}\n",
            &["word y", "var ::y global", "-> -:2:y"],
        ),
    ]);
}

#[test]
fn a_link_goes_where_its_target_is_set() {
    rows(&[
        (
            "set x 1\nproc f {} {\n    global x\n    puts $§x\n}\n",
            &["word $x", "var x linked by global to ::x", "-> -:1:x"],
        ),
        (
            "set x 1\nproc f {} {\n    global §x\n}\n",
            &["word x", "var x linked by global to ::x", "-> -:1:x"],
        ),
        // A target nothing sets: the link word.
        (
            "proc f {} {\n    global x\n    puts $§x\n}\n",
            &["word $x", "var x linked by global to ::x", "-> -:2:x"],
        ),
        (
            "namespace eval ns {\n    variable v 1\n    proc f {} {\n        variable v\n        puts $§v\n    }\n}\n",
            &["word $v", "var v linked by variable to ::ns::v", "-> -:2:v"],
        ),
        (
            "set o 1\nproc f {} {\n    upvar #0 o x\n    puts $§x\n}\n",
            &["word $x", "var x linked by upvar to ::o", "-> -:1:o"],
        ),
        // The caller's variable can't be known: the link word.
        (
            "proc f {} {\n    upvar 1 a x\n    puts $§x\n}\n",
            &["word $x", "var x linked by upvar to ?", "-> -:2:x"],
        ),
        (
            "proc f {} {\n    upvar b x\n    puts $§x\n}\n",
            &["word $x", "var x linked by upvar to ?", "-> -:2:x"],
        ),
    ]);
}

#[test]
fn a_qualified_name_is_a_global_or_namespace_variable() {
    rows(&[
        (
            "set ::x 1\nputs $§::x\n",
            &["word $::x", "var ::x global", "-> -:1:::x"],
        ),
        (
            "set §::ns::v 1\n",
            &["word ::ns::v", "var ::ns::v global", "-> -:1:::ns::v"],
        ),
        (
            "set x 1\nproc f {} {\n    puts $§::x\n}\n",
            &["word $::x", "var ::x global", "-> -:1:x"],
        ),
        // At the top level a name is the global one.
        (
            "set n 1\nputs $§n\n",
            &["word $n", "var ::n global", "-> -:1:n"],
        ),
    ]);
}

#[test]
fn a_namespace_body_reads_its_own_variable_else_the_global() {
    rows(&[
        (
            "set x 1\nnamespace eval ns {\n    puts $§x\n}\n",
            &["word $x", "var ::x global", "-> -:1:x"],
        ),
        (
            "namespace eval ns {\n    variable x 1\n    puts $§x\n}\n",
            &["word $x", "var ::ns::x global", "-> -:2:x"],
        ),
        // Nothing sets either: the namespace's.
        (
            "namespace eval ns {\n    puts $§x\n}\n",
            &["word $x", "var ::ns::x global"],
        ),
    ]);
}

#[test]
fn what_plume_cannot_place_names_no_variable() {
    rows(&[
        // A bare word passed to an unknown command, a computed name, a
        // value that is no variable, and a script plume can't place.
        ("proc f {} {\n    frob §abc\n}\n", &[]),
        ("proc f {} {\n    set §[lindex $names 0] 1\n}\n", &[]),
        (
            "proc f {} {\n    uplevel 1 {\n        puts $§x\n    }\n}\n",
            &[],
        ),
        ("proc f {} {\n    puts §hello\n}\n", &[]),
    ]);
    // The end-of-command write of an `if` is no place.
    assert_eq!(
        alone("proc f {a} {\n    if {$a} {set x 1} else {set x 2}\n    puts $§x\n}\n"),
        ["word $x", "var x local of proc ::f", "-> -:2:x", "-> -:2:x"]
    );
}

// --- workspace: variables ------------------------------------------------

#[test]
fn a_global_goes_to_the_files_the_file_sees() {
    // Set in the root and read in a sourced file.
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "set shared 1\nsource lib/a.tcl\n"),
                ("/w/lib/a.tcl", "puts $§shared\n"),
            ],
            &[]
        ),
        [
            "word $shared",
            "var ::shared global",
            "-> /w/main.tcl:1:shared"
        ]
    );
    // The file itself first, then the others in path order.
    assert_eq!(
        in_workspace(
            &[
                (
                    "/w/main.tcl",
                    "set shared 1\nsource lib/b.tcl\nsource lib/a.tcl\n"
                ),
                ("/w/lib/a.tcl", "set shared 2\nputs $§shared\n"),
                ("/w/lib/b.tcl", "set shared 3\n"),
            ],
            &[]
        ),
        [
            "word $shared",
            "var ::shared global",
            "-> -:1:shared",
            "-> /w/lib/b.tcl:1:shared",
            "-> /w/main.tcl:1:shared",
        ]
    );
}

#[test]
fn a_global_of_a_package_file_is_named() {
    let files = [
        ("/w/main.tcl", "package require foo\nputs $§foo::scale\n"),
        (
            "/ext/foo/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source /ext/foo/foo.tcl]\n",
        ),
        (
            "/ext/foo/foo.tcl",
            "namespace eval foo {\n    variable scale 2\n}\n",
        ),
    ];
    assert_eq!(
        in_workspace(&files, &["/ext"]),
        [
            "word $foo::scale",
            "var ::foo::scale global",
            "-> /ext/foo/foo.tcl:2:scale"
        ]
    );
}

#[test]
fn a_global_no_visible_file_sets_falls_back_to_the_workspaces_own_files() {
    // `setup.tcl` is loaded by the tool; nothing sources it.
    let files = [
        (
            "/w/main.tcl",
            "proc f {} {\n    global flag\n    puts $§flag\n}\n",
        ),
        ("/w/setup.tcl", "set flag 1\n"),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word $flag",
            "var flag linked by global to ::flag",
            "-> /w/setup.tcl:1:flag"
        ]
    );
    // Not a package file outside the workspace.
    let files = [
        (
            "/w/main.tcl",
            "proc f {} {\n    global flag\n    puts $§flag\n}\n",
        ),
        ("/ext/setup.tcl", "set flag 1\n"),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word $flag",
            "var flag linked by global to ::flag",
            "-> -:2:flag"
        ]
    );
}

#[test]
fn a_link_in_a_sourced_proc_and_a_namespace_read_go_to_other_files() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "set g 1\nsource lib.tcl\n"),
                ("/w/lib.tcl", "proc f {} {\n    global g\n    puts $§g\n}\n"),
            ],
            &[]
        ),
        [
            "word $g",
            "var g linked by global to ::g",
            "-> /w/main.tcl:1:g"
        ]
    );
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "set g 1\nsource lib.tcl\n"),
                ("/w/lib.tcl", "namespace eval ns {\n    puts $§g\n}\n"),
            ],
            &[]
        ),
        ["word $g", "var ::g global", "-> /w/main.tcl:1:g"]
    );
}

#[test]
fn a_possible_scripts_set_counts_and_a_bare_word_of_an_unknown_command_does_not() {
    let main = "source lib.tcl\nforeach_in_collection c $cells {\n    set seen 1\n}\nfrob nope\n";
    assert_eq!(
        in_workspace(
            &[("/w/main.tcl", main), ("/w/lib.tcl", "puts $§seen\n")],
            &[]
        ),
        ["word $seen", "var ::seen global", "-> /w/main.tcl:3:seen"]
    );
    assert_eq!(
        in_workspace(
            &[("/w/main.tcl", main), ("/w/lib.tcl", "puts $§nope\n")],
            &[]
        ),
        ["word $nope", "var ::nope global"]
    );
}

#[test]
fn a_script_that_may_be_data_is_not_read_through_a_scope_it_changes() {
    rows(&[
        // The holder's scope holds where nothing changes it.
        (
            "set a 1\nmywrap {\n    if {1} { puts $§a }\n}\n",
            &["word $a", "var ::a global", "-> -:1:a"],
        ),
        // A `proc` body, `uplevel`, `namespace eval`, `apply` are other scopes.
        (
            "set a 1\nmywrap {\n    proc inner {a} { puts $§a }\n}\n",
            &[],
        ),
        (
            "proc p {} {\n    set x 1\n    mywrap { uplevel 1 { puts $§x } }\n}\n",
            &[],
        ),
        (
            "set a 1\nmywrap {\n    namespace eval ns { puts $§a }\n}\n",
            &[],
        ),
        ("set a 1\nmywrap {\n    apply {{} { set §a 2 }}\n}\n", &[]),
    ]);
}

#[test]
fn a_variable_substitution_of_a_blank_name_names_nothing() {
    rows(&[("puts ${§\n", &[]), ("puts ${§ }\n", &[])]);
}

// --- classes -----------------------------------------------------------

#[test]
fn a_class_word_names_the_class_with_its_members_and_doc() {
    rows(&[
        (
            "# Does things.\noo::class create C {\n    constructor {a {b 1}} {puts hi}\n    method run {x} {}\n    forward size string length\n}\n§C new 1\n",
            &[
                "word C",
                "class ::C",
                "constructor constructor(a {b 1})",
                "method run(x)",
                "forward size(?)",
                "doc \"Does things.\"",
                "-> -:2:C",
            ],
        ),
        // The name in `oo::class create` and in `oo::define`.
        (
            "oo::class create §C {\n    method m {} {}\n}\n",
            &["word C", "class ::C", "method m()", "-> -:1:C"],
        ),
        (
            "oo::class create C {}\noo::define §C method extra {} {}\n",
            &["word C", "class ::C", "method extra()", "-> -:1:C"],
        ),
        // A class in a namespace, named from outside.
        (
            "namespace eval ns {\n    oo::class create K {}\n}\n§ns::K new\n",
            &["word ns::K", "class ::ns::K", "-> -:2:K"],
        ),
        // A `superclass` and a `mixin` word, in a script and in `oo::define`.
        (
            "oo::class create A {}\noo::class create B {\n    superclass §A\n}\n",
            &["word A", "class ::A", "-> -:1:A"],
        ),
        (
            "oo::class create M {}\noo::class create B {}\noo::define B mixin §M\n",
            &["word M", "class ::M", "-> -:1:M"],
        ),
        // Superclasses and mixins are `::key` for a visible class, else as
        // written.
        (
            "oo::class create A {}\noo::class create B {\n    superclass A Unknown\n    mixin A\n}\n§B new\n",
            &[
                "word B",
                "class ::B",
                "superclass ::A Unknown",
                "mixin ::A",
                "-> -:2:B",
            ],
        ),
    ]);
}

#[test]
fn a_class_word_names_nothing_it_cannot_place() {
    rows(&[
        // A constructor with an empty body is no constructor: Tcl deletes it.
        (
            "oo::class create C {\n    constructor {a} {}\n}\n§C new 1\n",
            &["word C", "class ::C", "-> -:1:C"],
        ),
        // A name that isn't a class, a computed name, a slot operation.
        ("§Unknown new\n", &[]),
        (
            "oo::class create $§name {}\n",
            &["word $name", "var ::name global"],
        ),
        (
            "oo::class create A {}\noo::class create B {\n    superclass §-append A\n}\n",
            &[],
        ),
        // `new` is not a command of its own.
        ("oo::class create A {}\nA §new\n", &[]),
    ]);
}

#[test]
fn a_class_of_another_file_is_named_with_its_file() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "source lib.tcl\n§Shape new\n"),
                (
                    "/w/lib.tcl",
                    "# A shape.\noo::class create Shape {\n    method area {} {}\n}\n"
                ),
            ],
            &[]
        ),
        [
            "word Shape",
            "class ::Shape",
            "method area()",
            "doc \"A shape.\"",
            "-> /w/lib.tcl:2:Shape"
        ]
    );
    // A class of a package outside the workspace.
    let files = [
        ("/w/main.tcl", "package require geo\n§geo::Ring new\n"),
        (
            "/ext/geo/pkgIndex.tcl",
            "package ifneeded geo 1.0 [list source /ext/geo/geo.tcl]\n",
        ),
        (
            "/ext/geo/geo.tcl",
            "namespace eval geo {\n    oo::class create Ring {}\n}\n",
        ),
    ];
    assert_eq!(
        in_workspace(&files, &["/ext"]),
        [
            "word geo::Ring",
            "class ::geo::Ring",
            "-> /ext/geo/geo.tcl:2:Ring"
        ]
    );
}

#[test]
fn a_class_no_visible_file_creates_falls_back_to_the_workspaces_own_files() {
    // `classes.tcl` is loaded by the tool; nothing sources it.
    let files = [
        ("/w/main.tcl", "§Widget new\n"),
        (
            "/w/classes.tcl",
            "oo::class create Widget {\n    method draw {} {}\n}\n",
        ),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word Widget",
            "class ::Widget",
            "method draw()",
            "-> /w/classes.tcl:1:Widget"
        ]
    );
    // The same for a class word that isn't a `new`.
    let files = [
        ("/w/main.tcl", "oo::define §Widget method x {} {}\n"),
        ("/w/classes.tcl", "oo::class create Widget {}\n"),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word Widget",
            "class ::Widget",
            "-> /w/classes.tcl:1:Widget"
        ]
    );
    // Not a package file outside the workspace.
    let files = [
        ("/w/main.tcl", "§Widget new\n"),
        ("/ext/classes.tcl", "oo::class create Widget {}\n"),
    ];
    assert_eq!(in_workspace(&files, &[]), Vec::<String>::new());
}

#[test]
fn a_method_names_a_variable_its_own_class_declares() {
    rows(&[
        (
            "oo::class create C {\n    variable v\n    method m {} {\n        puts $§v\n    }\n}\n",
            &["word $v", "var v class variable of ::C", "-> -:2:v"],
        ),
        // The declaration word itself.
        (
            "oo::class create C {\n    variable §v\n    method m {} {}\n}\n",
            &["word v", "var v class variable of ::C", "-> -:2:v"],
        ),
        // Every declaration of it, in a class body and in `oo::define`.
        (
            "oo::class create C {\n    variable v\n}\noo::define C variable v w\noo::define C method m {} {\n    puts $§v\n}\n",
            &[
                "word $v",
                "var v class variable of ::C",
                "-> -:2:v",
                "-> -:4:v",
            ],
        ),
        // A constructor too.
        (
            "oo::class create C {\n    variable v\n    constructor {} {\n        set §v 1\n    }\n}\n",
            &["word v", "var v class variable of ::C", "-> -:2:v"],
        ),
    ]);
}

#[test]
fn a_subclass_does_not_see_the_variable_its_superclass_declares() {
    // tclsh 8.6.17: `info exists v` is 0 in the subclass's method.
    rows(&[
        (
            "oo::class create P {\n    variable v\n}\noo::class create Q {\n    superclass P\n    method m {} {\n        set v 1\n        puts $§v\n    }\n}\n",
            &["word $v", "var v local of method m of ::Q", "-> -:7:v"],
        ),
        // A name the class doesn't declare is a local.
        (
            "oo::class create C {\n    variable v\n    method m {} {\n        puts $§w\n    }\n}\n",
            &["word $w", "var w local of method m of ::C"],
        ),
    ]);
}

#[test]
fn a_variable_a_class_of_another_file_declares_is_found_there() {
    let files = [
        (
            "/w/main.tcl",
            "source lib.tcl\noo::define C method m {} {\n    puts $§v\n}\n",
        ),
        ("/w/lib.tcl", "oo::class create C {\n    variable v\n}\n"),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word $v",
            "var v class variable of ::C",
            "-> /w/lib.tcl:2:v"
        ]
    );
}

// --- methods -----------------------------------------------------------

#[test]
fn my_m_names_the_definition_of_the_first_class_that_defines_it() {
    rows(&[
        (
            "oo::class create C {\n    method a {x} {}\n    method b {} {\n        my §a 1\n    }\n}\n",
            &["word a", "method ::C::a(x)", "-> -:2:a"],
        ),
        // The superclass's definition when the class has none.
        (
            "oo::class create P {\n    method m {} {}\n}\noo::class create Q {\n    superclass P\n    method run {} {\n        my §m\n    }\n}\n",
            &["word m", "method ::P::m()", "-> -:2:m"],
        ),
        // A class mixin's method runs before the class's own.
        (
            "oo::class create M {\n    method m {} {}\n}\noo::class create C {\n    mixin M\n    method m {} {}\n    method run {} {\n        my §m\n    }\n}\n",
            &["word m", "method ::M::m()", "-> -:2:m"],
        ),
    ]);
}

#[test]
fn my_m_in_a_class_also_names_the_override_of_each_subclass() {
    rows(&[
        (
            "oo::class create P {\n    method m {} {}\n    method run {} {\n        my §m\n    }\n}\noo::class create Q {\n    superclass P\n    method m {x} {}\n}\n",
            &[
                "word m",
                "method ::P::m()",
                "method ::Q::m(x)",
                "-> -:2:m",
                "-> -:9:m",
            ],
        ),
        // A subclass that doesn't override adds nothing.
        (
            "oo::class create P {\n    method m {} {}\n    method run {} {\n        my §m\n    }\n}\noo::class create Q {\n    superclass P\n}\n",
            &["word m", "method ::P::m()", "-> -:2:m"],
        ),
        // Overrides come in the subclasses' name order.
        (
            "oo::class create P {\n    method m {} {}\n    method run {} {\n        my §m\n    }\n}\noo::class create Z {\n    superclass P\n    method m {z} {}\n}\noo::class create A {\n    superclass P\n    method m {a} {}\n}\n",
            &[
                "word m",
                "method ::P::m()",
                "method ::A::m(a)",
                "method ::Z::m(z)",
                "-> -:2:m",
                "-> -:13:m",
                "-> -:9:m",
            ],
        ),
    ]);
}

#[test]
fn a_typed_receiver_and_a_named_object_name_their_classes_methods() {
    rows(&[
        (
            "oo::class create C {\n    method m {a} {}\n}\nset o [C new]\n$o §m 1\n",
            &["word m", "method ::C::m(a)", "-> -:2:m"],
        ),
        (
            "oo::class create C {\n    method m {} {}\n}\nC create obj\nobj §m\n",
            &["word m", "method ::C::m()", "-> -:2:m"],
        ),
        // The receiver's subclasses' overrides follow, as for `my`.
        (
            "oo::class create P {\n    method m {} {}\n}\noo::class create Q {\n    superclass P\n    method m {x} {}\n}\nset o [P new]\n$o §m\n",
            &[
                "word m",
                "method ::P::m()",
                "method ::Q::m(x)",
                "-> -:2:m",
                "-> -:6:m",
            ],
        ),
        // A receiver that isn't typed names nothing.
        ("oo::class create C {\n    method m {} {}\n}\n$o §m\n", &[]),
    ]);
}

#[test]
fn an_object_given_a_method_of_its_own_names_that_one() {
    // tclsh 8.6.17: `o m` returns "obj".
    rows(&[
        (
            "oo::class create C {\n    method m {} {}\n}\nC create o\noo::objdefine o method m {} {return obj}\no §m\n",
            &["word m", "method ::o::m()", "-> -:5:m"],
        ),
        (
            "oo::class create C {\n    method m {} {}\n}\nset o [C new]\noo::objdefine $o method m {} {}\n$o §m\n",
            &[],
        ),
        // Another object's definition doesn't touch it, nor does a class
        // `self` definition.
        (
            "oo::class create C {\n    method m {} {}\n}\nC create o\nC create p\noo::objdefine p method m {} {}\no §m\n",
            &["word m", "method ::C::m()", "-> -:2:m"],
        ),
    ]);
}

#[test]
fn a_forward_and_the_name_of_a_definition_are_methods() {
    rows(&[
        (
            "oo::class create C {\n    forward f string length\n    method run {} {\n        my §f\n    }\n}\n",
            &["word f", "forward ::C::f(?)", "-> -:2:f"],
        ),
        // The name word of a definition, with its doc comment.
        (
            "oo::class create C {\n    # Does m.\n    method §m {a b} {}\n}\n",
            &["word m", "method ::C::m(a b) doc=\"Does m.\"", "-> -:3:m"],
        ),
        (
            "oo::class create C {}\noo::define C method §m {} {}\n",
            &["word m", "method ::C::m()", "-> -:2:m"],
        ),
        (
            "oo::class create C {\n    forward §f string length\n}\n",
            &["word f", "forward ::C::f(?)", "-> -:2:f"],
        ),
    ]);
}

#[test]
fn what_is_no_method_of_a_class_names_nothing() {
    rows(&[
        // `destroy` is the object's, `next` and `self` are not methods, and
        // a method nobody defines is unknown.
        (
            "oo::class create C {\n    method m {} {\n        my §destroy\n    }\n}\n",
            &[],
        ),
        (
            "oo::class create C {\n    method m {} {\n        my §nosuch\n    }\n}\n",
            &[],
        ),
        (
            "oo::class create C {\n    method m {} {\n        §next\n    }\n}\n",
            &[
                "word next",
                "sig next | next ?arg ...? | Invoke the next implementation in the method chain",
            ],
        ),
        // Outside a method `my` has no class.
        ("oo::class create C {\n    method a {} {}\n}\nmy §a\n", &[]),
    ]);
}

#[test]
fn a_method_of_a_class_in_another_file_or_a_package_is_named_there() {
    assert_eq!(
        in_workspace(
            &[
                (
                    "/w/main.tcl",
                    "source lib.tcl\nset o [Shape new]\n$o §area\n"
                ),
                (
                    "/w/lib.tcl",
                    "oo::class create Shape {\n    # The area.\n    method area {} {}\n}\n"
                ),
            ],
            &[]
        ),
        [
            "word area",
            "method ::Shape::area() doc=\"The area.\"",
            "-> /w/lib.tcl:3:area"
        ]
    );
    let files = [
        (
            "/w/main.tcl",
            "package require geo\nset r [geo::Ring new]\n$r §area\n",
        ),
        (
            "/ext/geo/pkgIndex.tcl",
            "package ifneeded geo 1.0 [list source /ext/geo/geo.tcl]\n",
        ),
        (
            "/ext/geo/geo.tcl",
            "namespace eval geo {\n    oo::class create Ring {\n        method area {} {}\n    }\n}\n",
        ),
    ];
    assert_eq!(
        in_workspace(&files, &["/ext"]),
        [
            "word area",
            "method ::geo::Ring::area()",
            "-> /ext/geo/geo.tcl:3:area"
        ]
    );
    // An override in another visible file follows.
    assert_eq!(
        in_workspace(
            &[
                (
                    "/w/main.tcl",
                    "source base.tcl\nsource sub.tcl\nset o [Base new]\n$o §run\n"
                ),
                (
                    "/w/base.tcl",
                    "oo::class create Base {\n    method run {} {}\n}\n"
                ),
                (
                    "/w/sub.tcl",
                    "oo::class create Sub {\n    superclass Base\n    method run {x} {}\n}\n"
                ),
            ],
            &[]
        ),
        [
            "word run",
            "method ::Base::run()",
            "method ::Sub::run(x)",
            "-> /w/base.tcl:2:run",
            "-> /w/sub.tcl:3:run"
        ]
    );
}

fn outline_rows(src: &str) -> Vec<String> {
    fn walk(src: &str, depth: usize, outline: &[Outline], out: &mut Vec<String>) {
        for o in outline {
            let kind = match o.kind {
                OutlineKind::Namespace => "namespace",
                OutlineKind::Proc => "proc",
                OutlineKind::Class => "class",
                OutlineKind::Method => "method",
                OutlineKind::Constructor => "constructor",
            };
            out.push(format!(
                "{}{kind} {} detail={:?} range={:?} selection={:?}",
                "  ".repeat(depth),
                o.name,
                o.detail,
                slice(src, o.range),
                slice(src, o.selection),
            ));
            walk(src, depth + 1, &o.children, out);
        }
    }
    let mut out = Vec::new();
    walk(src, 0, &outline(&model(src)), &mut out);
    out
}

#[test]
fn the_outline_nests_namespaces_and_procs_as_written() {
    let src = "proc top {a {b 1}} {}\nnamespace eval outer {\n    namespace eval inner {\n        proc deep {} {}\n    }\n    proc mid args {}\n}\nif {1} {\n    proc cond {} {}\n}\nproc wraps {} {\n    proc nested {} {}\n}\n";
    assert_eq!(
        outline_rows(src),
        [
            "proc top detail=Some(\"a {b 1}\") range=\"proc top {a {b 1}} {}\" selection=\"top\"",
            "namespace outer detail=None range=\"namespace eval outer {\\n    namespace eval inner {\\n        proc deep {} {}\\n    }\\n    proc mid args {}\\n}\" selection=\"outer\"",
            "  namespace inner detail=None range=\"namespace eval inner {\\n        proc deep {} {}\\n    }\" selection=\"inner\"",
            "    proc deep detail=Some(\"\") range=\"proc deep {} {}\" selection=\"deep\"",
            "  proc mid detail=Some(\"args\") range=\"proc mid args {}\" selection=\"mid\"",
            "proc cond detail=Some(\"\") range=\"proc cond {} {}\" selection=\"cond\"",
            "proc wraps detail=Some(\"\") range=\"proc wraps {} {\\n    proc nested {} {}\\n}\" selection=\"wraps\"",
            "  proc nested detail=Some(\"\") range=\"proc nested {} {}\" selection=\"nested\"",
        ]
    );
}

#[test]
fn the_outline_skips_what_it_cannot_name() {
    // A computed name, a body that isn't braced, and a name that isn't
    // literal are not symbols; a proc whose parameters plume can't read has
    // no detail.
    let src = "proc $name {} {}\nnamespace eval $ns {\n    proc kept {} {}\n}\nnamespace eval lazy \"proc a {} {}\"\nproc odd $params {}\n";
    assert_eq!(
        outline_rows(src),
        [
            "proc kept detail=Some(\"\") range=\"proc kept {} {}\" selection=\"kept\"",
            "proc odd detail=None range=\"proc odd $params {}\" selection=\"odd\"",
        ]
    );
}

#[test]
fn the_outline_nests_a_class_with_its_definitions() {
    let src = "oo::class create C {\n    constructor {a {b 1}} {puts hi}\n    method m {x} {}\n    forward f string length\n    destructor {puts bye}\n    variable v\n}\n";
    assert_eq!(
        outline_rows(src),
        [
            "class C detail=None range=\"oo::class create C {\\n    constructor {a {b 1}} {puts hi}\\n    method m {x} {}\\n    forward f string length\\n    destructor {puts bye}\\n    variable v\\n}\" selection=\"C\"",
            "  constructor constructor detail=Some(\"a {b 1}\") range=\"constructor {a {b 1}} {puts hi}\" selection=\"constructor\"",
            "  method m detail=Some(\"x\") range=\"method m {x} {}\" selection=\"m\"",
            "  method f detail=None range=\"forward f string length\" selection=\"f\"",
            "  method destructor detail=None range=\"destructor {puts bye}\" selection=\"destructor\"",
        ]
    );
}

#[test]
fn a_one_command_define_is_a_class_with_one_child_of_the_same_range() {
    let src = "oo::define C method m {a} {}\noo::define D {\n    method n {} {}\n}\n";
    assert_eq!(
        outline_rows(src),
        [
            "class C detail=None range=\"oo::define C method m {a} {}\" selection=\"C\"",
            "  method m detail=Some(\"a\") range=\"oo::define C method m {a} {}\" selection=\"m\"",
            "class D detail=None range=\"oo::define D {\\n    method n {} {}\\n}\" selection=\"D\"",
            "  method n detail=Some(\"\") range=\"method n {} {}\" selection=\"n\"",
        ]
    );
    // A constructor of `oo::define`.
    assert_eq!(
        outline_rows("oo::define C constructor {a} {puts hi}\n"),
        [
            "class C detail=None range=\"oo::define C constructor {a} {puts hi}\" selection=\"C\"",
            "  constructor constructor detail=Some(\"a\") range=\"oo::define C constructor {a} {puts hi}\" selection=\"constructor\"",
        ]
    );
}

#[test]
fn a_class_in_an_if_body_or_a_namespace_is_a_symbol_and_what_it_cannot_name_is_not() {
    let src = "if {1} {\n    oo::class create Cond {}\n}\nnamespace eval ns {\n    oo::class create K {}\n}\noo::class create $name {}\noo::define $other method m {} {}\noo::class create Self {}\noo::define Self self method cm {} {}\noo::define Self self {\n    method cm2 {} {}\n}\n";
    let rows = outline_rows(src);
    let names: Vec<&str> = rows
        .iter()
        .map(|r| r.split(" detail=").next().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "class Cond",
            "namespace ns",
            "  class K",
            "class Self",
            // `self` definitions are the class object's, not the class's.
            "class Self",
            "class Self",
        ]
    );
}

// --- workspace ---------------------------------------------------------

#[test]
fn a_proc_in_a_sourced_file_is_named_with_its_file() {
    assert_eq!(
        in_workspace(
            &[
                ("/w/main.tcl", "source lib/a.tcl\n§helper 1\n"),
                ("/w/lib/a.tcl", "# Helps.\nproc helper {x} {}\n"),
            ],
            &[]
        ),
        [
            "word helper",
            "proc ::helper(x) doc=\"Helps.\"",
            "-> /w/lib/a.tcl:2:helper",
        ]
    );
}

#[test]
fn the_files_own_definitions_are_sites_of_the_file_navigated() {
    assert_eq!(
        in_workspace(
            &[
                (
                    "/w/main.tcl",
                    "source lib/a.tcl\nproc helper {} {}\n§helper\n"
                ),
                ("/w/lib/a.tcl", "proc helper {x} {}\n"),
            ],
            &[]
        ),
        [
            "word helper",
            "proc ::helper()",
            "proc ::helper(x)",
            "-> -:2:helper",
            "-> /w/lib/a.tcl:1:helper",
        ]
    );
}

#[test]
fn a_proc_in_a_package_outside_the_workspace_is_named() {
    let files = [
        ("/w/main.tcl", "package require foo\n§foo::x 1\n"),
        (
            "/ext/foo/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source /ext/foo/foo.tcl]\n",
        ),
        ("/ext/foo/foo.tcl", "# The x.\nproc foo::x {a} {}\n"),
    ];
    assert_eq!(
        in_workspace(&files, &["/ext"]),
        [
            "word foo::x",
            "proc ::foo::x(a) doc=\"The x.\"",
            "-> /ext/foo/foo.tcl:2:foo::x",
        ]
    );
}

#[test]
fn a_namespace_path_and_an_import_lead_to_the_proc() {
    let util = (
        "/w/util.tcl",
        "namespace eval util {\n    namespace export helper\n    proc helper {} {}\n}\n",
    );
    assert_eq!(
        in_workspace(
            &[
                (
                    "/w/main.tcl",
                    "source util.tcl\nnamespace eval app {\n    namespace path ::util\n    §helper\n}\n",
                ),
                util,
            ],
            &[]
        ),
        [
            "word helper",
            "proc ::util::helper()",
            "-> /w/util.tcl:3:helper"
        ]
    );
    assert_eq!(
        in_workspace(
            &[
                (
                    "/w/main.tcl",
                    "source util.tcl\nnamespace eval app {\n    namespace import ::util::helper\n    §helper\n}\n",
                ),
                util,
            ],
            &[]
        ),
        [
            "word helper",
            "proc ::util::helper()",
            "-> /w/util.tcl:3:helper"
        ]
    );
}

#[test]
fn a_call_no_file_it_sees_defines_falls_back_to_the_workspaces_procs() {
    // `procs.tcl` is loaded by the tool (`innovus -init`): nothing sources it.
    let files = [
        ("/w/main.tcl", "§place_it 1\n"),
        ("/w/procs.tcl", "proc place_it {n} {}\n"),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word place_it",
            "proc ::place_it(n)",
            "-> /w/procs.tcl:1:place_it"
        ]
    );
    // Not for a call that binds a signature: an unrelated `proc puts`
    // can't take over `puts`.
    let files = [
        ("/w/main.tcl", "§puts hi\n"),
        ("/w/procs.tcl", "proc puts {n} {}\n"),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word puts",
            "sig puts | puts ?-nonewline? ?channelId? string | Write to a channel",
        ]
    );
    // Nor from a package file outside the workspace.
    let files = [
        ("/w/main.tcl", "§place_it 1\n"),
        ("/ext/procs.tcl", "proc place_it {n} {}\n"),
    ];
    assert_eq!(in_workspace(&files, &[]), Vec::<String>::new());
}

#[test]
fn a_source_path_word_names_the_file_it_reads() {
    let files = [
        ("/w/main.tcl", "source §lib/a.tcl\n"),
        ("/w/lib/a.tcl", "proc helper {} {}\n"),
    ];
    assert_eq!(
        in_workspace(&files, &[]),
        [
            "word lib/a.tcl",
            "source /w/lib/a.tcl",
            "-> /w/lib/a.tcl:1:"
        ]
    );
    // A file that doesn't exist names nothing, and a computed path is the
    // variable it reads.
    let files = [("/w/main.tcl", "source §gone.tcl\n")];
    assert_eq!(in_workspace(&files, &[]), Vec::<String>::new());
    let files = [("/w/main.tcl", "source §$path\n")];
    assert_eq!(
        in_workspace(&files, &[]),
        ["word $path", "var ::path global"]
    );
}

#[test]
fn a_package_name_word_names_each_version_found() {
    let index = "package ifneeded foo 1.0 [list source /ext/foo/foo1.tcl]\npackage ifneeded foo 2.0 [list source /ext/foo/foo2.tcl]\n";
    let files = [
        ("/w/main.tcl", "package require §foo\n"),
        ("/ext/foo/pkgIndex.tcl", index),
        ("/ext/foo/foo1.tcl", ""),
        ("/ext/foo/foo2.tcl", ""),
    ];
    assert_eq!(
        in_workspace(&files, &["/ext"]),
        [
            "word foo",
            "package foo [1.0@/ext/foo/pkgIndex.tcl 2.0@/ext/foo/pkgIndex.tcl] files /ext/foo/foo1.tcl /ext/foo/foo2.tcl",
            "-> /ext/foo/foo1.tcl:1:",
            "-> /ext/foo/foo2.tcl:1:",
        ]
    );
    // A requirement keeps only the versions that satisfy it.
    let files = [
        ("/w/main.tcl", "package require §foo 2.0\n"),
        ("/ext/foo/pkgIndex.tcl", index),
        ("/ext/foo/foo1.tcl", ""),
        ("/ext/foo/foo2.tcl", ""),
    ];
    assert_eq!(
        in_workspace(&files, &["/ext"]),
        [
            "word foo",
            "package foo [2.0@/ext/foo/pkgIndex.tcl] files /ext/foo/foo2.tcl",
            "-> /ext/foo/foo2.tcl:1:",
        ]
    );
}

#[test]
fn a_bundled_package_ships_with_tcl_and_a_missing_one_names_nothing() {
    let files = [("/w/main.tcl", "package require §http\n")];
    assert_eq!(
        in_workspace(&files, &[]),
        ["word http", "package http [] files "]
    );
    let files = [("/w/main.tcl", "package require §nosuchpkg\n")];
    assert_eq!(in_workspace(&files, &[]), Vec::<String>::new());
    // A version nobody has.
    let files = [
        ("/w/main.tcl", "package require §foo 3.0\n"),
        (
            "/ext/foo/pkgIndex.tcl",
            "package ifneeded foo 1.0 [list source /ext/foo/foo.tcl]\n",
        ),
        ("/ext/foo/foo.tcl", ""),
    ];
    assert_eq!(in_workspace(&files, &["/ext"]), Vec::<String>::new());
}

fn symbols(workspace: &Workspace, query: &str) -> Vec<String> {
    workspace
        .symbols(query)
        .iter()
        .map(|s| format!("{} {}", s.name, s.path.display()))
        .collect()
}

#[test]
fn workspace_symbols_match_in_order_ignoring_case() {
    let workspace = ws(
        &[
            (
                "/w/b.tcl",
                "proc Alpha {} {}\nnamespace eval ns {\n    proc beta {} {}\n}\n",
            ),
            ("/w/a.tcl", "proc alpha_two {} {}\nproc gamma {} {}\n"),
            ("/ext/pkg.tcl", "proc alpha_ext {} {}\n"),
        ],
        &[],
    );
    assert_eq!(
        symbols(&workspace, ""),
        [
            "alpha_two /w/a.tcl",
            "gamma /w/a.tcl",
            "Alpha /w/b.tcl",
            "ns::beta /w/b.tcl",
        ]
    );
    // The query's characters in order, case ignored.
    assert_eq!(
        symbols(&workspace, "ALPH"),
        ["alpha_two /w/a.tcl", "Alpha /w/b.tcl"]
    );
    assert_eq!(symbols(&workspace, "nsb"), ["ns::beta /w/b.tcl"]);
    // A leading `::` is the name's own, which the symbols leave out.
    assert_eq!(symbols(&workspace, "::ns::b"), ["ns::beta /w/b.tcl"]);
    assert_eq!(symbols(&workspace, "gm"), ["gamma /w/a.tcl"]);
    assert_eq!(symbols(&workspace, "ab"), Vec::<String>::new());
    // Out of order is no match, and a package file outside the roots has none.
    assert_eq!(symbols(&workspace, "ba"), ["ns::beta /w/b.tcl"]);
    assert_eq!(symbols(&workspace, "ext"), Vec::<String>::new());
}

fn all_symbols(workspace: &Workspace, query: &str) -> Vec<String> {
    workspace
        .symbols(query)
        .iter()
        .map(|s| {
            let kind = match s.kind {
                OutlineKind::Namespace => "namespace",
                OutlineKind::Proc => "proc",
                OutlineKind::Class => "class",
                OutlineKind::Method => "method",
                OutlineKind::Constructor => "constructor",
            };
            format!(
                "{kind} {} in {} {}",
                s.name,
                s.container.as_deref().unwrap_or("-"),
                s.path.display()
            )
        })
        .collect()
}

#[test]
fn workspace_symbols_list_classes_and_methods_beside_procs() {
    let workspace = ws(
        &[
            (
                "/w/b.tcl",
                "namespace eval ns {\n    oo::class create K {\n        method run {} {}\n    }\n}\nproc helper {} {}\n",
            ),
            (
                "/w/a.tcl",
                "proc first {} {}\noo::class create A {\n    constructor {} {puts hi}\n    method go {} {}\n    forward fw string length\n}\noo::define A method more {} {}\n",
            ),
            (
                "/ext/pkg.tcl",
                "oo::class create Ext {\n    method e {} {}\n}\n",
            ),
        ],
        &[],
    );
    // Path order, then source order; no constructor, no package file.
    assert_eq!(
        all_symbols(&workspace, ""),
        [
            "proc first in - /w/a.tcl",
            "class A in - /w/a.tcl",
            "method go in A /w/a.tcl",
            "method fw in A /w/a.tcl",
            "method more in A /w/a.tcl",
            "class ns::K in - /w/b.tcl",
            "method run in ns::K /w/b.tcl",
            "proc helper in - /w/b.tcl",
        ]
    );
    // A method matches by its own name, a class by its qualified name.
    assert_eq!(all_symbols(&workspace, "go"), ["method go in A /w/a.tcl"]);
    assert_eq!(
        all_symbols(&workspace, "nsk"),
        ["class ns::K in - /w/b.tcl"]
    );
    // The class's name is not part of its method's.
    assert_eq!(all_symbols(&workspace, "kru"), Vec::<String>::new());
    assert_eq!(all_symbols(&workspace, "ext"), Vec::<String>::new());
}

proptest! {
    /// No text, and no offset in it, makes navigation panic; a word it
    /// names is inside the text.
    #[test]
    fn never_panics(src in common::TCL_SOURCE) {
        let model = model(&src);
        let navigation = Navigation {
            model: &model,
            registry: &REGISTRY,
            path: None,
            workspace: None,
        };
        let end = TextSize::try_from(src.len()).unwrap();
        for at in 0..=src.len() {
            let offset = TextSize::try_from(at).unwrap();
            if let Some(named) = navigation.named_at(offset) {
                prop_assert!(named.range.end() <= end);
            }
        }
        std::hint::black_box(outline(&model));
    }
}

proptest! {
    /// The same in a workspace of files that source and require each
    /// other, and its symbols.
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
                std::hint::black_box(navigation.named_at(TextSize::try_from(at).unwrap()));
            }
        }
        std::hint::black_box(workspace.symbols("a"));
    }
}

/// The tables of the files a file sees are kept from one request to the
/// next, and dropped by an update.
#[test]
fn a_second_hover_builds_no_table() {
    let main = "source [file join [file dirname [info script]] lib.tcl]\nfirst\nadded\n";
    let mut host = MemoryHost::new(&[("/w/main.tcl", main), ("/w/lib.tcl", "proc first {} {}\n")]);
    let mut cache = SummaryCache::new();
    let files = [PathBuf::from("/w/main.tcl"), PathBuf::from("/w/lib.tcl")];
    let options = WorkspaceOptions {
        roots: vec![PathBuf::from("/w")],
        ..WorkspaceOptions::default()
    };
    let mut workspace = Workspace::build_cached(&mut host, &files, &options, &mut cache);
    let model = model(main);
    let hover = |workspace: &Workspace, word: &str| {
        let navigation = Navigation {
            model: &model,
            registry: &REGISTRY,
            path: Some(Path::new("/w/main.tcl")),
            workspace: Some(workspace),
        };
        let at = TextSize::try_from(main.rfind(word).unwrap()).unwrap();
        navigation.named_at(at).is_some()
    };
    assert!(hover(&workspace, "first"));
    let built = tables_built(&workspace);
    assert!(built > 0);
    assert!(hover(&workspace, "first"));
    assert_eq!(tables_built(&workspace), built);
    assert!(!hover(&workspace, "added"));

    host.set("/w/lib.tcl", "proc first {} {}\nproc added {} {}\n");
    workspace
        .update(&mut host, &mut cache, &[PathBuf::from("/w/lib.tcl")])
        .unwrap();
    assert!(hover(&workspace, "added"));
}

#[test]
fn a_word_in_an_arm_that_never_runs_answers_as_if_it_ran() {
    rows(&[
        (
            "proc f {a} {}\nif 0 {\n    §f 1\n}\n",
            &["word f", "proc ::f(a)", "-> -:1:f"],
        ),
        (
            "proc f {a} {}\nif 1 {} else {\n    §f 1\n}\n",
            &["word f", "proc ::f(a)", "-> -:1:f"],
        ),
        // A dead condition of `elseif`.
        (
            "proc f {a} {}\nif 1 {} elseif {[§f 1]} {}\n",
            &["word f", "proc ::f(a)", "-> -:1:f"],
        ),
        // Arms within arms.
        (
            "proc f {a} {}\nif 0 {if 1 {} else {§f 1}}\n",
            &["word f", "proc ::f(a)", "-> -:1:f"],
        ),
        // An arm that doesn't parse.
        (
            "proc f {a} {}\nif 0 {\n    §f \"a\"b\n    set x {\n}\n",
            &[],
        ),
        (
            "proc f {a} {}\nif 0 {\n    §f \"a\"b\n}\n",
            &["word f", "proc ::f(a)", "-> -:1:f"],
        ),
        // A definition in a never-run arm is known inside the arms of its
        // file.
        (
            "if 0 {proc g {x} {}}\nif 0 {§g 1}\n",
            &["word g", "proc ::g(x)", "-> -:1:g"],
        ),
        // And nowhere else.
        ("if 0 {proc g {x} {}}\n§g 1\n", &[]),
        // A variable of an arm, and the one it reads.
        (
            "proc p {} {\n    set v 1\n    if 0 {puts $§v}\n}\n",
            &["word $v", "var v local of proc ::p", "-> -:2:v"],
        ),
        (
            "if 0 {\n    set ::g 1\n    puts $::§g\n}\n",
            &["word $::g", "var ::g global", "-> -:2:::g"],
        ),
    ]);
}

/// Each row's order was run in tclsh 8.6.17.
#[test]
fn next_self_and_constructors_lead_to_what_they_run() {
    rows(&[
        // A mixin runs before the class, and its `next` runs the class's.
        (
            "oo::class create M {\n    method m {} {§next}\n}\noo::class create K {\n    mixin M\n    method m {} {}\n}\n",
            &["word next", "method ::K::m()", "-> -:6:m"],
        ),
        (
            "oo::class create A {\n    constructor {x} {puts a}\n}\noo::class create B {\n    superclass A\n    constructor {x y} {§next $y}\n}\n",
            &[
                "word next",
                "constructor ::A::constructor(x)",
                "-> -:2:constructor",
            ],
        ),
        (
            "oo::class create A {\n    constructor {x} {puts a}\n}\noo::class create B {\n    superclass A\n    constructor {} {§nextto A z}\n}\n",
            &[
                "word nextto",
                "constructor ::A::constructor(x)",
                "-> -:2:constructor",
            ],
        ),
        (
            "oo::class create A {\n    constructor {x} {puts a}\n}\nA §new 1\n",
            &[
                "word new",
                "constructor ::A::constructor(x)",
                "-> -:2:constructor",
            ],
        ),
        (
            "oo::class create A {\n    constructor {x} {puts a}\n}\noo::class create B {\n    superclass A\n}\nB §create b 1\n",
            &[
                "word create",
                "constructor ::A::constructor(x)",
                "-> -:2:constructor",
            ],
        ),
        // The class `nextto` names.
        (
            "oo::class create A {}\noo::class create B {\n    superclass A\n    method m {} {nextto §A}\n}\n",
            &["word A", "class ::A", "-> -:1:A"],
        ),
        // An exported method through `[self]`.
        (
            "oo::class create S {\n    method run {} {[self] §ex}\n    method ex {} {}\n}\n",
            &["word ex", "method ::S::ex()", "-> -:3:ex"],
        ),
        // An unexported one isn't there from outside.
        (
            "oo::class create S {\n    method Hid {} {}\n    method run {} {[self] §Hid}\n}\n",
            &[],
        ),
        // The methods of `oo::objdefine`, as a command and in a script.
        (
            "oo::class create O {\n    method a {} {}\n}\nO create o\noo::objdefine o method a {} {}\no §a\n",
            &["word a", "method ::o::a()", "-> -:5:a"],
        ),
        (
            "oo::class create O {\n    method b {} {}\n}\nO create o\noo::objdefine o {\n    method c {} {}\n}\no §c\n",
            &["word c", "method ::o::c()", "-> -:6:c"],
        ),
        // A class's method still answers beside them.
        (
            "oo::class create O {\n    method b {} {}\n}\nO create o\noo::objdefine o method c {} {}\no §b\n",
            &["word b", "method ::O::b()", "-> -:2:b"],
        ),
        // A computed `oo::objdefine`, or a definition that may do more.
        (
            "oo::class create O {\n    method a {} {}\n}\nO create o\noo::objdefine $x method a {} {}\no §a\n",
            &[],
        ),
        (
            "oo::class create O {\n    method a {} {}\n}\nO create o\noo::objdefine o {\n    deletemethod a\n}\no §a\n",
            &[],
        ),
    ]);
}

// tclsh 8.6: a namespace with no `y` of its own writes the global one.
#[test]
fn a_namespace_write_of_a_global_names_the_global() {
    rows(&[
        (
            "set ::y 1\nnamespace eval ns { set §y 2 }\n",
            &["word y", "var ::y global", "-> -:1:::y", "-> -:2:y"],
        ),
        (
            "set ::y 1\nnamespace eval ns { variable y; set §y 2 }\n",
            &["word y", "var ::ns::y global", "-> -:2:y", "-> -:2:y"],
        ),
    ]);
}
