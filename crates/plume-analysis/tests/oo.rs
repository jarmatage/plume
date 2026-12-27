//! The `TclOO` class model: methods, constructors, superclasses and mixins,
//! objects and typed receivers.

mod common;

use common::{classes, model, receivers};

#[test]
fn definitions() {
    let src = "oo::class create C {\n    superclass B\n    mixin -append M\n    variable v\n    constructor {a {b 1}} {list $a}\n    method m {x} {}\n    method Priv {} {}\n    forward fw puts\n    export Priv\n}";
    assert_eq!(
        classes(src),
        ["C created vars=v super=B mixin=M ctor(a,b) m(x)+ Priv()- fw(?)+ export=Priv"]
    );
    let src =
        "oo::define D method m2 {} {}\noo::define D unexport m2\noo::define D superclass -set A";
    assert_eq!(classes(src), ["D super=A m2()+ unexport=m2"]);
}

#[test]
fn definition_forms() {
    // The script form, the single-definition form and a definition script
    // in a class named by a relative name in a namespace.
    assert_eq!(
        classes(
            "oo::define D {\n    method a {} {}\n    forward f puts x\n}\noo::define D method b {x} {}"
        ),
        ["D a()+ f(?)+ b(x)+"]
    );
    assert_eq!(
        classes("namespace eval ns {oo::class create C {superclass B; mixin M N}}"),
        ["ns::C created super=B mixin=M,N"]
    );
    // The superclass is written in the definition command's namespace.
    let m = model("namespace eval ns {oo::class create C {superclass B}}");
    let supers = &m.classes[0].superclasses;
    assert_eq!(supers.len(), 1);
    assert_eq!(
        (supers[0].name.as_str(), supers[0].namespace.as_str()),
        ("B", "::ns")
    );
    // A method with params plume can't read, abbreviations of the definition
    // command, and a constructor with none.
    assert_eq!(
        classes(
            "oo::class create C {\n    method m $p {}\n    constructor $p {list}\n}\noo::define C meth n {a} {}"
        ),
        ["C created ctor(?) m(?)+ n(a)+"]
    );
    assert_eq!(classes("oo::define C constructor {} {list}"), ["C ctor()"]);
    // Tcl deletes a constructor with an empty body, whatever its params.
    for params in ["{}", "{a {b 1}}", "$p"] {
        assert_eq!(
            classes(&format!("oo::define C constructor {params} {{}}")),
            ["C ctor-deleted"]
        );
    }
    // A destructor isn't a method.
    assert_eq!(classes("oo::define C destructor {}"), ["C"]);
    // Object-level definitions aren't the class's.
    assert_eq!(
        classes(
            "oo::define C {self method m {} {}; self mixin M; self export m}\noo::objdefine C method n {} {}"
        ),
        ["C"]
    );
    // Definitions of objects make no class, complete or not.
    assert_eq!(
        model("oo::objdefine obj method m {} {}\noo::objdefine obj method").classes,
        []
    );
    // The range is the definition command's.
    let m = model("oo::define C method m {} {}");
    let range = m.classes[0].methods[0].range;
    assert_eq!((u32::from(range.start()), u32::from(range.end())), (0, 27));
}

#[test]
fn dynamic_methods_and_supers() {
    for (src, expected) in [
        ("oo::define E deletemethod x", "E dyn-methods"),
        ("oo::define E renamemethod x y", "E dyn-methods"),
        ("oo::define E filter f", "E dyn-methods"),
        ("oo::define E method $n {} {}", "E dyn-methods"),
        (
            "oo::define E method {*}$m",
            "E dyn-methods dyn-supers dyn-vars",
        ),
        ("oo::define E forward $n puts", "E dyn-methods"),
        ("oo::define E export $n", "E dyn-methods"),
        (
            "oo::define E unexport {*}$n",
            "E dyn-methods dyn-supers dyn-vars",
        ),
        ("oo::define E superclass $b", "E dyn-supers"),
        (
            "oo::define E superclass {*}$b",
            "E dyn-methods dyn-supers dyn-vars",
        ),
        ("oo::define E mixin A $b", "E mixin=A dyn-supers"),
        ("oo::define E mixin -clear", "E dyn-supers"),
        ("oo::define E superclass -prepend A", "E super=A dyn-supers"),
        // A definition script plume can't read, or a definition command it
        // can't bind.
        ("oo::define E $script", "E dyn-methods dyn-supers dyn-vars"),
        ("oo::define E {*}$defs", "E dyn-methods dyn-supers dyn-vars"),
        ("oo::define E {$cmd x}", "E dyn-methods dyn-supers dyn-vars"),
        (
            "oo::define E {bogus x}",
            "E dyn-methods dyn-supers dyn-vars",
        ),
        (
            "oo::define E {if {$x} {method m {} {}}}",
            "E dyn-methods dyn-supers",
        ),
        (
            "oo::class create E $defs",
            "E created dyn-methods dyn-supers dyn-vars",
        ),
        ("oo::define E method m", "E dyn-methods dyn-supers dyn-vars"),
    ] {
        assert_eq!(classes(src), [expected], "src: {src:?}");
    }
    // A literal definition of every kind but `filter` stays static.
    assert_eq!(
        classes(
            "oo::define E {variable x; method m {} {}; export m; mixin -set A; superclass -append B}"
        ),
        ["E vars=x super=B mixin=A m()+ export=m"]
    );
}

/// In a file, a definition of a method exports it again and an `unexport`
/// after it counts (tclsh 8.6.17: `unexport m; method m {} {}` leaves `m`
/// callable from outside). An `unexport` that may not run doesn't count.
#[test]
fn unexports_follow_the_definitions() {
    for (src, expected) in [
        (
            "oo::class create C {method m {} {}; method n {} {}; unexport m n}",
            "C created m()+ n()+ unexport=m,n",
        ),
        (
            "oo::class create C {forward f puts; unexport f}",
            "C created f(?)+ unexport=f",
        ),
        (
            "oo::class create C {unexport m; method m {} {}}",
            "C created m()+",
        ),
        (
            "oo::class create C {forward f puts; unexport f g}\noo::define C forward f list",
            "C created f(?)+ f(?)+ unexport=g",
        ),
        (
            "oo::class create C {method m {} {}; unexport m; unexport m}\noo::define C method m {} {}",
            "C created m()+ m()+",
        ),
        (
            "oo::class create C {method m {} {}}\nproc hide {} {oo::define C unexport m}",
            "C created m()+",
        ),
        (
            "oo::class create C {method m {} {}}\nif {$x} {oo::define C {unexport m}}",
            "C created m()+",
        ),
        // The whole class may not be there, but where it is, `m` is hidden.
        (
            "if {$x} {oo::class create C {method m {} {}; unexport m}}",
            "C created m()+ unexport=m",
        ),
        // One of two classes with the name, of which one runs.
        (
            "if {$x} {oo::class create C {method m {} {}}} else {oo::class create C {method m {} {}; unexport m}}",
            "C created m()+ m()+",
        ),
        (
            "oo::class create C {unexport m $n}",
            "C created unexport=m dyn-methods",
        ),
    ] {
        assert_eq!(classes(src), [expected], "src: {src:?}");
    }
}

/// The constructor that a file's definitions leave a class: the last one
/// (tclsh 8.6.17), but `ctor(?)` when definitions that disagree may each be
/// the last to run.
#[test]
fn several_constructors() {
    let k = "oo::class create K {constructor {a} {list $a}}";
    let ab = "oo::define K constructor {a b} {list $a}";
    for (src, expected) in [
        (
            "oo::class create K {constructor {a} {list $a}; constructor {a b} {list $a}}"
                .to_owned(),
            "ctor(a,b)",
        ),
        (format!("{k}\n{ab}"), "ctor(a,b)"),
        (
            format!("{k}\nnamespace eval ns {{oo::define ::K constructor {{x}} {{list $x}}}}"),
            "ctor(x)",
        ),
        // A class that isn't there otherwise has the one it is made with.
        (format!("if {{$x}} {{{k}}}"), "ctor(a)"),
        (format!("proc make {{}} {{{k}}}"), "ctor(a)"),
        // `if` may not run, a proc may not be called, or be called late.
        (format!("{k}\nif {{$x}} {{{ab}}}"), "ctor(?)"),
        (format!("{k}\nproc late {{}} {{{ab}}}"), "ctor(?)"),
        (format!("proc late {{}} {{{ab}}}\n{k}"), "ctor(?)"),
        (format!("{k}\nafter idle {{{ab}}}"), "ctor(?)"),
        (format!("oo::class create K\nif {{$x}} {{{ab}}}"), "ctor(?)"),
        // One of two classes with the name, of which one runs.
        (
            format!(
                "if {{$x}} {{{k}}} else {{oo::class create K {{constructor {{a b}} {{list $a}}}}}}"
            ),
            "ctor(?)",
        ),
        (
            format!("if {{$x}} {{{k}}} else {{oo::class create K}}"),
            "ctor(?)",
        ),
        (
            format!("if {{$x}} {{oo::class create K}} else {{{k}}}"),
            "ctor(?)",
        ),
        // They agree, or a later one surely runs.
        (format!("if {{$x}} {{{k}}} else {{{k}}}"), "ctor(a)"),
        (format!("{k}\nif {{$x}} {{{k}}}"), "ctor(a)"),
        (format!("{k}\nif {{$x}} {{{ab}}}\n{ab}"), "ctor(a,b)"),
    ] {
        assert_eq!(
            classes(&src),
            [format!("K created {expected}")],
            "src: {src:?}"
        );
    }
    // Made afresh without one, it has none.
    assert_eq!(
        classes(&format!("{k}\nK destroy\noo::class create K")),
        ["K created"]
    );
}

/// A `forward` whose name isn't literal may define any method, in each form
/// of definition.
#[test]
fn computed_forward_names() {
    for (src, expected) in [
        (
            "oo::class create C {forward $n puts}",
            "C created dyn-methods",
        ),
        (
            "oo::class create C {forward [name] puts; method m {} {}}",
            "C created m()+ dyn-methods",
        ),
        ("oo::define C {forward a$n puts}", "C dyn-methods"),
        (
            "oo::class create C {forward {*}$f}",
            "C created dyn-methods dyn-supers dyn-vars",
        ),
        // The command it forwards to may be computed.
        ("oo::define C {forward f $cmd x}", "C f(?)+"),
    ] {
        assert_eq!(classes(src), [expected], "src: {src:?}");
    }
}

#[test]
fn unknown_class_words_make_every_class_dynamic() {
    assert_eq!(
        classes("oo::define $c {method m {} {}}\noo::class create F"),
        ["F created dyn-methods dyn-supers dyn-vars"]
    );
    assert_eq!(
        classes("oo::define $c method m {} {}\noo::class create F"),
        ["F created dyn-methods dyn-supers"]
    );
    assert_eq!(
        classes("oo::define {*}$c method m {} {}\noo::class create F"),
        ["F created dyn-methods dyn-supers dyn-vars"]
    );
    // Also the classes created before the command.
    assert_eq!(
        classes("oo::class create F\noo::class create G\noo::define $c superclass A"),
        [
            "F created dyn-methods dyn-supers",
            "G created dyn-methods dyn-supers"
        ]
    );
}

#[test]
fn relative_class_words_may_name_a_global_class() {
    // In a namespace, `oo::define C` may define the global C.
    assert_eq!(
        classes("oo::class create C\nnamespace eval ns {oo::define C method m {} {}}"),
        ["C created dyn-methods dyn-supers", "ns::C m()+"]
    );
    assert_eq!(
        classes("oo::class create C\nnamespace eval $n {oo::define C {method m {} {}}}"),
        ["C created dyn-methods dyn-supers dyn-vars"]
    );
    // A qualified name, or one in the global namespace, is exact.
    assert_eq!(
        classes(
            "oo::class create C\nnamespace eval ns {oo::define ::C method m {} {}}\noo::define C superclass A"
        ),
        ["C created super=A m()+"]
    );
}

#[test]
fn objects() {
    let m = model(
        "oo::class create C\nC create obj 1\nnamespace eval ns {C create o2}\noo::objdefine obj method x {} {}",
    );
    let objects: Vec<String> = m
        .objects
        .iter()
        .map(|o| format!("{} {} {}", o.name, o.class.name, o.class.namespace))
        .collect();
    assert_eq!(objects, ["obj C ::", "ns::o2 C ::ns"]);
    assert_eq!(m.objdefined, ["obj"]);
    assert!(!m.dynamic_objdefine);
    // Classes aren't objects; nor are creations plume can't read.
    let m = model(
        "oo::class create A\noo::object create o\n::oo::class create B\n$c create x\nC create $n\nC new\nC create",
    );
    assert!(m.objects.is_empty(), "{:?}", m.objects);
    assert!(!m.dynamic_objdefine);
    // Objects made in an unknown namespace are keyed only when absolute.
    let m = model("proc p {} {C create ::q}\nnamespace eval $n {C create r}");
    assert_eq!(m.objects.len(), 1);
    assert_eq!(m.objects[0].name, "q");
}

#[test]
fn objdefine() {
    let m = model("oo::objdefine [self] method x {} {}");
    assert!(m.dynamic_objdefine);
    assert_eq!(m.objdefined, [] as [&str; 0]);
    for src in [
        "oo::objdefine $o method x {} {}",
        "oo::objdefine {*}$o method x {} {}",
    ] {
        let m = model(src);
        assert!(m.dynamic_objdefine, "src: {src:?}");
        assert!(m.objdefined.is_empty(), "src: {src:?}");
    }
    let m =
        model("oo::objdefine a {method x {} {}}\nnamespace eval ns {oo::objdefine ::b export x}");
    assert_eq!(m.objdefined, ["a", "::b"]);
    assert!(!m.dynamic_objdefine);
    // `oo::define C self …` defines the class object.
    let m = model(
        "oo::class create C {self method new {} {}}\noo::define D self forward create list\nnamespace eval ns {oo::class create E {self {method x {} {}}}}",
    );
    assert_eq!(m.objdefined, ["C", "D", "ns::E"]);
    assert!(!m.dynamic_objdefine);
    let m = model("oo::define $c self method new {} {}");
    assert!(m.dynamic_objdefine);
}

#[test]
fn receivers_are_typed_by_their_writes() {
    assert_eq!(
        receivers("proc p {} {\n    set o [C new]\n    $o m 1\n}"),
        ["3 C ::"]
    );
    assert_eq!(receivers("set o [C create x]\n$o m"), ["2 C ::"]);
    assert_eq!(
        receivers("namespace eval ns {\nset o [C new 1 2]\n$o m\n$o n\n}"),
        ["3 C ::ns", "4 C ::ns"]
    );
    // The same class twice, and reads or mentions between the writes.
    assert_eq!(
        receivers("proc p {} {set o [C new]; puts $o; set o [C create y]; $o m}"),
        ["1 C ::"]
    );
    // The object's name needn't be literal.
    assert_eq!(receivers("set o [C create $n]\n$o m"), ["2 C ::"]);
    // Methods have no namespace plume knows.
    assert_eq!(
        receivers("oo::class create K {method m {} {set o [C new]; $o m}}"),
        ["1 C "]
    );
}

#[test]
fn receivers_abstain() {
    for src in [
        // Another write, or a different class.
        "proc p {} {set o [C new]; set o x; $o m}",
        "proc p {} {set o [C new]; set o [D new]; $o m}",
        "proc p {} {set o [C new]; set o [C new]; incr o; $o m}",
        "proc p {} {set o [C new]; foreach o $l {}; $o m}",
        "proc p {} {set o [C new]; if {$c} {set o [C new]} else {set o [C new]}; $o m}",
        // Never written here.
        "proc p {o} {$o m}",
        "proc p {} {$o m}",
        // The scope may write it in ways plume can't see.
        "proc p {} {set o [C new]; eval $s; $o m}",
        "proc p {} {set o [C new]; upvar 1 o o; $o m}",
        "proc p {} {global o; set o [C new]; $o m}",
        // A name that isn't a plain variable.
        "set o [C new]\n$o(x) m",
        "set o [C new]\n${o}x m",
        "set o [C new]\n$::o m",
        "set o [C new]\n\"$o\" m",
        "set o [C new]\n{*}$o m",
        "set o [C new]\n$o$p m",
        // The value isn't a single construction.
        "set o [C new]x\n$o m",
        "set o \"[C new]\"\n$o m",
        "set o [C new; D new]\n$o m",
        "set o [list [C new]]\n$o m",
        "set o [$c new]\n$o m",
        "set o [C clone]\n$o m",
        "set o [C create]\n$o m",
        "set o [C create {*}$a]\n$o m",
        "set o [C new]\nset o(x) 1\n$o m",
    ] {
        assert!(
            receivers(src).is_empty(),
            "src: {src:?} {:?}",
            receivers(src)
        );
    }
}
