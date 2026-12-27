//! Renaming a proc or a variable: the places it changes, and the reasons
//! it is refused. A row marks the cursor with `§` and gives the new name;
//! an edit is a line with the place of the name it replaces, a refusal a
//! line `refused ...`.
//!
//! Every row that depends on how Tcl reads a name was checked against
//! tclsh 8.6 (see the phase's findings).

mod common;

use plume_analysis::{Edit, Refusal};

use common::Fixture;

/// The edits of a rename, or the refusal, as lines.
fn show(f: &Fixture, new_name: &str) -> Vec<String> {
    let place = |s: &plume_analysis::Site| f.site(s);
    match f.nav(|nav, texts| nav.rename(f.at, new_name, texts)) {
        Ok(edits) => edits
            .iter()
            .map(|Edit { path, range }| f.place(path.as_deref(), *range))
            .collect(),
        Err(Refusal::NotRenamed) => vec!["refused not renamed".to_owned()],
        Err(Refusal::InvalidName) => vec!["refused invalid name".to_owned()],
        Err(Refusal::Outside(sites)) => {
            let mut out = vec!["refused outside".to_owned()];
            out.extend(sites.iter().map(place));
            out
        }
        Err(Refusal::NotSet) => vec!["refused not set".to_owned()],
        Err(Refusal::Unproven(sites)) => {
            let mut out = vec!["refused unproven".to_owned()];
            out.extend(sites.iter().map(place));
            out
        }
        Err(Refusal::Dynamic(site)) => vec![format!("refused dynamic {}", place(&site))],
        Err(Refusal::Taken(None)) => vec!["refused taken bundled".to_owned()],
        Err(Refusal::Taken(Some(site))) => vec![format!("refused taken {}", place(&site))],
    }
}

fn rows(rows: &[(&str, &str, &[&str])]) {
    for (marked, new_name, expected) in rows {
        let f = Fixture::alone(marked);
        assert_eq!(show(&f, new_name), *expected, "{marked:?} -> {new_name}");
    }
}

#[test]
fn a_proc_is_renamed_at_its_definition_and_every_call_by_the_tail() {
    rows(&[
        (
            "namespace eval ns {\n    proc f {} {}\n    f\n}\n::ns::§f\n",
            "g",
            &["-:2:f", "-:3:f", "-:5:f"],
        ),
        // Conditional variants go together.
        (
            "proc f {a} {}\nif {1} { proc f {a b} {} }\n§f 1\n",
            "g",
            &["-:1:f", "-:2:f", "-:3:f"],
        ),
        // Unrelated procs of other namespaces stay.
        (
            "proc f {} {}\nnamespace eval ns {\n    proc f {} {}\n    f\n}\n§f\n",
            "g",
            &["-:1:f", "-:6:f"],
        ),
    ]);
}

#[test]
fn a_variable_name_ends_where_tcl_ends_it() {
    rows(&[
        (
            "proc p {} {\n    set §x 1\n    return [expr {$x+1}]\n}\n",
            "y",
            &["-:2:x", "-:3:x"],
        ),
        (
            "proc p {} {\n    set §x 1\n    puts \"$x.$x: $x-1 $x,$x\"\n}\n",
            "y",
            &["-:2:x", "-:3:x", "-:3:x", "-:3:x", "-:3:x", "-:3:x"],
        ),
        (
            "set §g 1\nproc p {} { global g; return [expr {$g*2}] }\n",
            "h",
            &["-:1:g", "-:2:g", "-:2:g"],
        ),
        // `$x::y` is another variable, and `$xy` is too.
        (
            "proc p {} {\n    set §x 1\n    puts $xy$x::y\n}\n",
            "z",
            &["-:2:x"],
        ),
    ]);
}

#[test]
fn the_literal_words_of_export_and_import_are_renamed() {
    rows(&[(
        "namespace eval lib {\n    proc §f {} {}\n    namespace export f\n}\nnamespace import ::lib::f\n",
        "g",
        &["-:2:f", "-:3:f", "-:5:f"],
    )]);
}

#[test]
fn a_proc_is_refused_where_a_use_cannot_be_proven() {
    rows(&[
        (
            "proc §f {} {}\nlsort -command f $l\n",
            "g",
            &["refused unproven", "-:2:f"],
        ),
        (
            "proc §f {} {}\nputs \"f $x\"\n",
            "g",
            &["refused unproven", "-:2:f"],
        ),
        (
            "proc §f {} {}\nrename f h\n",
            "g",
            &["refused unproven", "-:2:f"],
        ),
        (
            "proc §f {} {}\ninfo procs f\n",
            "g",
            &["refused unproven", "-:2:f"],
        ),
        // A comment is no place.
        ("proc §f {} {}\n# f is old\n", "g", &["-:1:f"]),
    ]);
}

#[test]
fn a_new_name_is_refused_when_it_is_invalid_or_taken() {
    rows(&[
        ("proc §f {} {}\n", "a b", &["refused invalid name"]),
        ("proc §f {} {}\n", "-a", &["refused invalid name"]),
        ("proc §f {} {}\n", "list", &["refused taken bundled"]),
        (
            "proc §f {} {}\nproc g {} {}\nf\n",
            "g",
            &["refused taken -:2:g"],
        ),
        // The tool's command, called by that name.
        (
            "proc §f {} {}\nfrob 1\n",
            "frob",
            &["refused taken -:2:frob"],
        ),
        // Words that are no command don't hide a call by the new name.
        (
            "proc §f {} {}\nset report 1\nproc report2 {} {}\nreport\n",
            "report",
            &["refused taken -:4:report"],
        ),
        // A call that finds its proc in an outer namespace would find the
        // new name in its own first.
        (
            "proc §f {} {}\nnamespace eval ns {\n    proc g {} {}\n    proc q {} { f }\n}\n",
            "g",
            &["refused taken -:3:g"],
        ),
        // The same name changes nothing.
        ("proc §f {} {}\nf\n", "f", &[]),
    ]);
}

#[test]
fn a_local_is_renamed_with_its_substitutions() {
    rows(&[
        (
            "proc p {} {\n    set §x 1\n    puts ${x}\n    puts $x(i)\n    foreach {k x} $l {}\n}\nproc q {} { set x 2 }\n",
            "z",
            &["-:2:x", "-:3:x", "-:4:x", "-:5:x"],
        ),
        // A parameter with a default.
        (
            "proc p {{§x 1}} {\n    puts $x\n}\n",
            "z",
            &["-:1:x", "-:2:x"],
        ),
    ]);
}

#[test]
fn a_local_linked_by_global_renames_the_global() {
    rows(&[
        (
            "set g 1\nproc p {} {\n    global §g\n    puts $g\n}\n",
            "h",
            &["-:1:g", "-:3:g", "-:4:g"],
        ),
        // An `upvar #0` alias renames the alias only; the other word is
        // the global's.
        (
            "set o 1\nproc p {} {\n    upvar #0 o §x\n    puts $x\n}\n",
            "y",
            &["-:3:x", "-:4:x"],
        ),
        (
            "set §o 1\nproc p {} {\n    upvar #0 o x\n    puts $x\n}\n",
            "n",
            &["-:1:o", "-:3:o"],
        ),
    ]);
}

#[test]
fn a_local_is_refused_where_the_body_may_use_names_plume_cannot_see() {
    rows(&[
        (
            "proc p {} {\n    set §x 1\n    eval $s\n}\n",
            "z",
            &["refused dynamic -:1:p"],
        ),
        // A bare word passed to an unknown command may be the variable.
        (
            "proc p {} {\n    set §x 1\n    frob x\n}\n",
            "z",
            &["refused unproven", "-:3:x"],
        ),
        // One passed to a proc that reaches nothing is a string.
        (
            "proc q {a} {}\nproc p {} {\n    set §x 1\n    q x\n}\n",
            "z",
            &["-:3:x"],
        ),
        // A callee that links into its caller by a name the call hides.
        (
            "proc q {} { upvar 1 x v }\nproc p {} {\n    set §x 1\n    q\n}\n",
            "z",
            &["refused dynamic -:2:p"],
        ),
    ]);
}

#[test]
fn a_variable_is_refused_when_its_new_name_is_invalid_or_taken() {
    rows(&[
        ("proc p {} { set §x 1 }\n", "a-b", &["refused invalid name"]),
        ("proc p {§a} { }\n", "args", &["refused invalid name"]),
        (
            "proc p {} {\n    set §x 1\n    set y 2\n}\n",
            "y",
            &["refused taken -:3:y"],
        ),
        (
            "set g 1\nset h 2\nproc p {} { global §g }\n",
            "h",
            &["refused taken -:2:h"],
        ),
    ]);
}

#[test]
fn a_global_is_refused_a_name_a_scope_that_links_it_already_has() {
    rows(&[
        // The scope of the link has an `h` of its own.
        (
            "set g 1\nproc p {} {\n    global g\n    set h 2\n    puts $g\n}\nputs $§g\n",
            "h",
            &["refused taken -:4:h"],
        ),
        // Another proc's `h` is no clash.
        (
            "set g 1\nproc p {} { global g; puts $g }\nproc q {} { set h 2 }\nputs $§g\n",
            "h",
            &["-:1:g", "-:2:g", "-:2:g", "-:4:g"],
        ),
    ]);
}

#[test]
fn a_global_that_nothing_sets_is_refused() {
    rows(&[("proc p {} { puts $§g }\n", "h", &["refused not set"])]);
}

#[test]
fn a_class_a_class_variable_and_a_bundled_command_are_not_renamed() {
    rows(&[
        ("oo::class create §C {}\n", "D", &["refused not renamed"]),
        (
            "oo::class create C {\n    variable §v\n}\n",
            "w",
            &["refused not renamed"],
        ),
        ("§puts hi\n", "say", &["refused not renamed"]),
        // A `my variable` link belongs to the object.
        (
            "oo::class create C {\n    variable v\n    method m {} {\n        my variable §v\n    }\n}\n",
            "w",
            &["refused not renamed"],
        ),
    ]);
}

#[test]
fn a_definition_outside_the_workspace_is_refused() {
    let f = Fixture::in_workspace(
        &[
            ("/w/main.tcl", "package require foo\nfoo::§x\n"),
            (
                "/p/foo/pkgIndex.tcl",
                "package ifneeded foo 1.0 [list source [file join $dir foo.tcl]]\n",
            ),
            ("/p/foo/foo.tcl", "proc foo::x {} {}\n"),
        ],
        &["/p"],
    );
    assert_eq!(show(&f, "y"), ["refused outside", "/p/foo/foo.tcl:1:x"]);
}

#[test]
fn a_rename_changes_every_own_file() {
    let f = Fixture::in_workspace(
        &[
            ("/w/main.tcl", "source lib/a.tcl\nf\n"),
            ("/w/lib/a.tcl", "proc §f {} {}\nf\n"),
            ("/w/other.tcl", "f\n"),
        ],
        &[],
    );
    assert_eq!(
        show(&f, "g"),
        ["-:1:f", "-:2:f", "/w/main.tcl:2:f", "/w/other.tcl:1:f"]
    );
}

/// Text Tcl never runs: its proven uses are renamed, and a word there that
/// isn't proven stays as it is.
#[test]
fn a_rename_leaves_unproven_words_of_arms_that_never_run() {
    rows(&[(
        "proc f {} {}\nif 0 {\n    f\n    puts \"f\"\n}\n§f\n",
        "g",
        &["-:1:f", "-:3:f", "-:6:f"],
    )]);
}

#[test]
fn a_rename_can_be_prepared_in_an_arm_that_never_runs() {
    for (marked, expected) in [
        ("proc f {} {}\nif 0 {\n    §f\n}\n", "f"),
        ("if 0 {\n    proc g {} {}\n    §g\n}\n", "g"),
        ("proc p {} {\n    set v 1\n    if 0 {puts $§v}\n}\n", "v"),
    ] {
        let f = Fixture::alone(marked);
        let name = f.nav(|nav, _| {
            let found = nav.prepare_rename(f.at).expect("it is renamed");
            found.map(|(_, name)| name)
        });
        assert_eq!(name.as_deref(), Some(expected), "{marked:?}");
    }
}

#[test]
fn a_rename_reaches_the_proven_uses_in_arms_that_never_run() {
    rows(&[
        // A proc, from a live word and from a dead one.
        (
            "proc §f {} {}\nif 0 {\n    f\n}\nf\n",
            "g",
            &["-:1:f", "-:3:f", "-:5:f"],
        ),
        (
            "proc f {} {}\nif 0 {\n    §f\n}\nf\n",
            "g",
            &["-:1:f", "-:3:f", "-:5:f"],
        ),
        // Defined in both arms.
        (
            "if 0 {\n    proc f {} {}\n} else {\n    proc f {} {}\n}\n§f\n",
            "g",
            &["-:2:f", "-:4:f", "-:6:f"],
        ),
        // A local of a live proc, from either side.
        (
            "proc p {} {\n    set §v 1\n    if 0 {puts $v; set v 2}\n}\n",
            "w",
            &["-:2:v", "-:3:v", "-:3:v"],
        ),
        (
            "proc p {} {\n    set v 1\n    if 0 {puts $§v}\n}\n",
            "w",
            &["-:2:v", "-:3:v"],
        ),
        // A local of a proc only the arm has.
        (
            "if 0 {\n    proc p {} {\n        set v 1\n        puts $§v\n    }\n}\n",
            "w",
            &["-:3:v", "-:4:v"],
        ),
        // A global.
        (
            "set ::g 1\nif 0 {puts $::g}\nputs $::§g\n",
            "h",
            &["-:1:g", "-:2:g", "-:3:g"],
        ),
        // A word plume can't prove doesn't stand in the way, and stays.
        (
            "proc §f {} {}\nif 0 {\n    puts f\n    f\n}\n",
            "g",
            &["-:1:f", "-:4:f"],
        ),
        // Nor does a use of the new name there.
        (
            "proc §f {} {}\nif 0 {\n    proc g {} {}\n    g\n}\n",
            "g",
            &["-:1:f"],
        ),
    ]);
}

#[test]
fn a_rename_changes_the_arms_that_never_run_of_other_files() {
    let f = Fixture::in_workspace(
        &[
            ("/w/main.tcl", "source a.tcl\nif 0 {f}\n"),
            ("/w/a.tcl", "proc §f {} {}\n"),
        ],
        &[],
    );
    assert_eq!(show(&f, "g"), ["-:1:f", "/w/main.tcl:2:f"]);
}

#[test]
fn a_local_is_renamed_in_an_uplevel_0_script() {
    rows(&[(
        "proc p {} {\n    set §x 1\n    uplevel 0 {puts $x}\n    uplevel #0 {puts $x}\n}\n",
        "y",
        &["-:2:x", "-:3:x"],
    )]);
}

#[test]
fn a_local_that_a_callback_may_read_is_refused() {
    let proc = |body: &str| format!("proc p {{}} {{\n    set §x 1\n    {body}\n}}\n");
    for (body, expected) in [
        (
            "bind . <Key> {puts $x}",
            &["refused unproven", "-:3:$x"][..],
        ),
        (
            "$w bind item <1> {puts $x}",
            &["refused unproven", "-:3:$x"],
        ),
        (
            "button .b -command {puts $x}",
            &["refused unproven", "-:3:$x"],
        ),
        (
            "scrollbar .s -yscrollcommand {puts $x}",
            &["refused unproven", "-:3:$x"],
        ),
        // Nested in another unknown command.
        (
            "bind . <Key> {after_idle {puts $x}}",
            &["refused unproven", "-:3:$x"],
        ),
        // Vendor loops are what most braced bodies are.
        ("foreach_in_collection c $l {puts $x}", &["-:2:x", "-:3:x"]),
        ("bind . <Key> {puts hi}", &["-:2:x"]),
    ] {
        let f = Fixture::alone(&proc(body));
        assert_eq!(show(&f, "y"), *expected, "{body}");
    }
}

#[test]
fn a_bare_word_passed_to_a_proc_of_another_file_is_a_string_when_it_cannot_reach() {
    let main = "source lib.tcl\nproc p {} {\n    set §x 1\n    other x\n    return $x\n}\n";
    for (lib, renamed) in [
        ("proc other {v} {puts $v}\n", true),
        ("proc other {v} {upvar 1 $v it; set it 2}\n", false),
        // Through a third file.
        ("source third.tcl\nproc other {v} {reach $v}\n", false),
        ("proc other {v} {global x; puts $x}\n", true),
        // Nothing defines it.
        ("", false),
    ] {
        let f = Fixture::in_workspace(
            &[
                ("/w/main.tcl", main),
                ("/w/lib.tcl", lib),
                ("/w/third.tcl", "proc reach {n} {upvar 2 $n it; set it 3}\n"),
            ],
            &[],
        );
        let got = show(&f, "y");
        assert_eq!(!got[0].starts_with("refused"), renamed, "{lib}: {got:?}");
    }
}

// tclsh 8.6: a namespace-level write of a name the namespace doesn't have
// writes the global of that name when there is one already.
#[test]
fn a_global_is_renamed_where_a_namespace_writes_it() {
    rows(&[
        (
            "set ::§y 1\nnamespace eval ns {\n    set y 2\n    incr y\n    puts $y\n}\n",
            "z",
            &["-:1:y", "-:3:y", "-:4:y", "-:5:y"],
        ),
        (
            "set ::§y 1\nnamespace eval ns {\n    foreach y {1 2} {}\n    lappend y 3\n}\n",
            "z",
            &["-:1:y", "-:3:y", "-:4:y"],
        ),
        // The namespace has its own.
        (
            "set ::§y 1\nnamespace eval ns {\n    variable y\n    set y 2\n}\n",
            "z",
            &["-:1:y"],
        ),
        // Set after: the namespace's is made first.
        (
            "namespace eval ns {\n    set y 2\n}\nset ::§y 1\n",
            "z",
            &["-:4:y"],
        ),
        // A `global` in a body plume only guesses is a script.
        (
            "set ::§g 1\nproc p {l} {\n    foreach_in_collection c $l {\n        global g\n        puts $g\n    }\n}\n",
            "h",
            &["-:1:g", "-:4:g", "-:5:g"],
        ),
    ]);
}

#[test]
fn a_global_another_file_sets_is_refused_where_a_namespace_writes_the_name() {
    for marked in [
        "namespace eval ns {\n    set §y 2\n}\n",
        "namespace eval ns {\n    set y 2\n}\nputs $::§y\n",
    ] {
        let f = Fixture::in_workspace(
            &[("/w/main.tcl", marked), ("/w/setup.tcl", "set y 1\n")],
            &[],
        );
        assert_eq!(show(&f, "z"), ["refused unproven", "-:2:y"], "{marked:?}");
    }
    // With no global of the name the variable is the namespace's.
    let f = Fixture::in_workspace(
        &[("/w/main.tcl", "namespace eval ns {\n    set §y 2\n}\n")],
        &[],
    );
    assert_eq!(show(&f, "z"), ["-:2:y"]);
}

#[test]
fn a_method_is_renamed_with_its_overrides() {
    rows(&[
        (
            "oo::class create A {\n    method §run {} {}\n    method go {} {my run; [self] run}\n    export run\n}\noo::class create B {\n    superclass A\n    method run {} {next}\n}\nset o [B new]\n$o run\n",
            "walk",
            &[
                "-:2:run", "-:3:run", "-:3:run", "-:4:run", "-:8:run", "-:11:run",
            ],
        ),
        // A mixin is of the hierarchy, and so are `forward`, `filter` and
        // `unexport`.
        (
            "oo::class create M {\n    method §run {} {}\n}\noo::class create A {\n    mixin M\n    method run {} {next}\n    forward go my run\n    unexport run\n}\n",
            "walk",
            &["-:2:run", "-:6:run", "-:7:run", "-:8:run"],
        ),
        (
            "oo::class create A {\n    method §run {} {}\n    renamemethod run old\n}\noo::define A deletemethod run\n",
            "walk",
            &["-:2:run", "-:3:run", "-:5:run"],
        ),
        // Another hierarchy keeps its own.
        (
            "oo::class create A {\n    method §run {} {my run}\n}\noo::class create Z {\n    method run {} {my run}\n}\n",
            "walk",
            &["-:2:run", "-:2:run"],
        ),
    ]);
}

#[test]
fn a_method_is_refused_where_a_call_cannot_be_proven() {
    let class = "oo::class create A {\n    method §run {} {}\n}\n";
    for (rest, line) in [
        ("$o run\n", "-:4:run"),
        ("lsort -command [list $o run] $l\n", "-:4:run"),
        ("set o [A new]\nfrob $o run\n", "-:5:run"),
        ("oo::define A {superclass Nowhere}\n", "-:1:A"),
        (
            "set o [A new]\noo::objdefine $o method run {} {}\n",
            "-:5:run",
        ),
    ] {
        let f = Fixture::alone(&format!("{class}{rest}"));
        let got = show(&f, "walk");
        assert_eq!(got[0], "refused unproven", "{rest}: {got:?}");
        assert!(got.contains(&line.to_owned()), "{rest}: {got:?}");
    }
    // Words that only look like it: a subcommand, a variable, a parameter.
    let f = Fixture::alone(&format!(
        "{class}dict get $d run\nset run 1\nproc p {{run}} {{}}\nstring length run_\n"
    ));
    let got = show(&f, "walk");
    assert_eq!(got[0], "refused unproven", "{got:?}");
    assert_eq!(got.len(), 2, "the key of `dict get` alone: {got:?}");
}

#[test]
fn a_method_is_not_renamed_to_a_name_that_is_taken_or_changes_the_export() {
    let src = "oo::class create A {\n    method §run {} {}\n    method go {} {}\n}\n";
    rows(&[
        (src, "go", &["refused taken -:3:go"]),
        (src, "destroy", &["refused taken bundled"]),
        (src, "Walk", &["refused invalid name"]),
        (src, "a b", &["refused invalid name"]),
        (
            "oo::class create A {\n    method §unknown {args} {}\n}\n",
            "other",
            &["refused not renamed"],
        ),
    ]);
}

#[test]
fn a_method_is_renamed_in_every_file_of_its_hierarchy() {
    let base = "oo::class create A {\n    method §run {} {}\n}\n";
    let f = Fixture::in_workspace(
        &[
            ("/w/base.tcl", base),
            (
                "/w/sub.tcl",
                "source base.tcl\noo::class create B {\n    superclass A\n    method run {} {next}\n}\nset b [B new]\n$b run\n",
            ),
        ],
        &[],
    );
    let got = show(&f, "walk");
    assert!(!got[0].starts_with("refused"), "{got:?}");
    assert_eq!(got.len(), 3, "{got:?}");
    // A definition outside the workspace's files.
    let f = Fixture::in_workspace(
        &[
            (
                "/w/main.tcl",
                "package require base\noo::class create B {\n    superclass A\n    method §run {} {next}\n}\n",
            ),
            (
                "/lib/base/pkgIndex.tcl",
                "package ifneeded base 1 [list source [file join $dir base.tcl]]\n",
            ),
            (
                "/lib/base/base.tcl",
                "package provide base 1\noo::class create A {\n    method run {} {}\n}\n",
            ),
        ],
        &["/lib"],
    );
    let got = show(&f, "walk");
    assert_eq!(got[0], "refused outside", "{got:?}");
}

// Both programs print `m-b-a` twice under tclsh 8.6.14.
#[test]
fn a_renamed_method_leaves_a_program_that_still_runs() {
    let f = Fixture::alone(
        "oo::class create M {\n    method §walk {} {return m-[next]}\n}\noo::class create A {\n    mixin M\n    method walk {} {return a}\n    forward go my walk\n    method both {} {return [my walk][self]}\n}\noo::class create B {\n    superclass A\n    method walk {} {return b-[next]}\n    unexport walk\n    export walk\n}\nset o [B new]\nputs [$o walk]\nputs [$o go]\n",
    );
    let mut text = "oo::class create M {\n    method walk {} {return m-[next]}\n}\noo::class create A {\n    mixin M\n    method walk {} {return a}\n    forward go my walk\n    method both {} {return [my walk][self]}\n}\noo::class create B {\n    superclass A\n    method walk {} {return b-[next]}\n    unexport walk\n    export walk\n}\nset o [B new]\nputs [$o walk]\nputs [$o go]\n".to_owned();
    let mut edits = f
        .nav(|n, texts| n.rename(f.at, "stroll", texts))
        .expect("the method is renamed");
    edits.reverse();
    for edit in edits {
        text.replace_range(std::ops::Range::<usize>::from(edit.range), "stroll");
    }
    assert_eq!(
        text,
        "oo::class create M {\n    method stroll {} {return m-[next]}\n}\noo::class create A {\n    mixin M\n    method stroll {} {return a}\n    forward go my stroll\n    method both {} {return [my stroll][self]}\n}\noo::class create B {\n    superclass A\n    method stroll {} {return b-[next]}\n    unexport stroll\n    export stroll\n}\nset o [B new]\nputs [$o stroll]\nputs [$o go]\n"
    );
}

// tclsh 8.6: each of these runs `m`, so none may be left with the old name.
#[test]
fn a_method_named_where_a_call_is_made_later_is_refused() {
    for body in [
        "set c [namespace code {my m}]; {*}$c",
        "after 0 [namespace code {my m}]",
        "lsort -command {my m} {b a}",
        "trace add variable v write {my m}",
        "set cmd {my m}; {*}$cmd",
        "dict create cb {my m}",
        "apply [list {} {my m} [self namespace]]",
        "set cmd \"my m\"; {*}$cmd",
        "foreach s {z m} {my $s}",
    ] {
        let f = Fixture::alone(&format!(
            "oo::class create A {{\n    method §m {{}} {{}}\n    method go {{}} {{ {body} }}\n}}\n"
        ));
        let got = show(&f, "n");
        assert_eq!(got[0], "refused unproven", "{body}: {got:?}");
    }
}

#[test]
fn a_method_of_a_global_receiver_that_another_place_sets_is_refused() {
    let classes = "oo::class create C {\n    method §m {} {}\n}\noo::class create D {\n    method m {} {}\n}\nset o [C new]\n";
    for rest in [
        "proc f {} {global o; set o [D new]}\n$o m\n",
        "set ::o [D new]\n$o m\n",
        "namespace eval :: {set o [D new]}\n$o m\n",
    ] {
        let f = Fixture::alone(&format!("{classes}{rest}"));
        let got = show(&f, "n");
        assert_eq!(got[0], "refused unproven", "{rest}: {got:?}");
    }
    let f = Fixture::alone(&format!("{classes}$o m\n"));
    assert_eq!(show(&f, "n"), ["-:2:m", "-:8:m"]);
}

#[test]
fn a_method_is_not_renamed_to_a_name_that_unknown_answers() {
    let f = Fixture::alone(
        "oo::class create A {\n    method §m {} {}\n    method unknown {name args} {}\n}\nset a [A new]\n$a n\n",
    );
    assert_eq!(show(&f, "n"), ["refused taken -:6:n"]);
}

#[test]
fn a_global_that_is_unset_before_a_namespace_writes_it_is_not_taken_for_it() {
    rows(&[(
        "set ::§y 1\nunset ::y\nnamespace eval ns {set y 2}\n",
        "z",
        &["refused unproven", "-:3:y"],
    )]);
}

#[test]
fn a_bare_word_passed_to_a_proc_that_was_renamed_onto_is_unproven() {
    let f = Fixture::in_workspace(
        &[
            (
                "/w/main.tcl",
                "source lib.tcl\nproc p {} {\n    set §x 1\n    h x\n    return $x\n}\n",
            ),
            (
                "/w/lib.tcl",
                "proc h {v} {}\nproc real {v} {upvar 1 $v it}\nrename h {}\nrename real h\n",
            ),
        ],
        &[],
    );
    let got = show(&f, "y");
    assert_eq!(got[0], "refused unproven", "{got:?}");
}
