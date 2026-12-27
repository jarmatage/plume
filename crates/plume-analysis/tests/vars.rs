//! Variable events, links and the scope flags that make rules abstain.

mod common;

use common::{described, events, model, scopes};
use plume_analysis::Cause;

#[track_caller]
fn check_events(src: &str, expected: &[&str]) {
    assert_eq!(events(src), expected, "src: {src:?}");
}

#[track_caller]
fn check_scope(src: &str, id: usize, expected: &str) {
    assert_eq!(scopes(src)[id], expected, "src: {src:?}");
}

const EVENT_ROWS: &[(&str, &[&str])] = &[
    (
        "proc p {a {b 1}} {\n    set x $a\n    puts $x(1)\n}",
        &[
            "0 mention p",
            "1 param a",
            "1 param b",
            "1 assign x",
            "1 read a",
            "1 read x()",
        ],
    ),
    (
        "foreach {k v} $d {lappend out $k}",
        &[
            "0 write? k",
            "0 write? v",
            "0 read d",
            "0 assign out",
            "0 read k",
        ],
    ),
    (
        "proc p {n} {global g; upvar 1 $n local; variable v 1}",
        &[
            "0 mention p",
            "1 param n",
            "1 link g",
            "1 read n",
            "1 link local",
            "1 link v",
        ],
    ),
    (
        "proc p {} {redirect -variable rpt {report_timing}; puts $rpt}",
        &[
            "0 mention p",
            "1 maybe rpt",
            "1 maybe report_timing",
            "1 read rpt",
        ],
    ),
    (
        "proc p {} {lappend out {*}$items; return $out}",
        &["0 mention p", "1 maybe out", "1 read items", "1 read out"],
    ),
    (
        "proc setit {n} {upvar 1 $n v; set v 1}\nproc p {} {setit res; return $res}",
        &[
            "0 mention setit",
            "1 param n",
            "1 read n",
            "1 link v",
            "1 assign v",
            "0 mention p",
            "2 maybe res",
            "2 read res",
        ],
    ),
    (
        "proc p {} {array set a {}; set a(k) 1; unset a; info exists a}",
        &[
            "0 mention p",
            "1 assign a(*)",
            "1 assign a()",
            "1 unset a",
            "1 exists a",
        ],
    ),
    (
        "oo::class create C {\n    variable v\n    method m {a} {return $v$a}\n}",
        &["0 mention C", "1 param a", "1 read v", "1 read a"],
    ),
    (
        "apply {{x} {expr {$x + $y}}} 1",
        &["1 param x", "1 read x", "1 read y"],
    ),
    (
        "proc p {} {uplevel 1 {set y $z}}",
        &["0 mention p", "2 assign y", "2 read z"],
    ),
    (
        "namespace eval ns {variable a 1; proc q {} {variable a; return $a}}",
        &[
            "0 mention ns",
            "1 link a",
            "1 mention q",
            "2 link a",
            "2 read a",
        ],
    ),
    (
        "proc p {s} {regexp {(a)} $s -> m}",
        &[
            "0 mention p",
            "1 param s",
            "1 read s",
            "1 write? ->",
            "1 write? m",
        ],
    ),
    (
        "proc p {} {set t {$q and ${r}}}",
        &["0 mention p", "1 assign t", "1 mention q", "1 mention r"],
    ),
    (
        "proc p {} {my variable a b}",
        &["0 mention p", "1 link a", "1 link b"],
    ),
];

#[test]
fn events_table() {
    for (src, expected) in EVENT_ROWS {
        check_events(src, expected);
    }
}

#[test]
fn scope_flags() {
    check_scope("proc p {n} {set $n 1}", 1, "1 proc ::p(n) dw");
    check_scope("proc p {} {eval $c}", 1, "1 proc ::p() dw dr");
    check_scope("proc p {} {eval {set x 1}}", 1, "1 proc ::p()");
    check_scope("proc p {} {subst {$x}}", 1, "1 proc ::p() dr");
    check_scope(
        "proc p {} {if {[info exists x]} {puts $x}}",
        1,
        "1 proc ::p() guarded=1",
    );
    // Fix round 1: `array exists` guards too.
    check_scope(
        "proc p {} {if {[array exists a]} {puts $a(x)}}",
        1,
        "1 proc ::p() guarded=1",
    );
    check_scope("proc p {} {dict with d {}}", 1, "1 proc ::p() dw dr");
    check_scope("oo::define D method m {} {}", 1, "1 method D() cd");
    check_scope("proc p {} {source x.tcl}", 1, "1 proc ::p() dw dr");
}

#[test]
fn guarded_range_is_the_whole_command() {
    let src = "proc p {} {if {![info exists x]} {set x 0}; return $x}";
    let m = model(src);
    let guarded = &m.scopes[1].guarded;
    assert_eq!(guarded.len(), 1);
    let start = usize::from(guarded[0].range.start());
    let end = usize::from(guarded[0].range.end());
    assert_eq!(&src[start..end], "if {![info exists x]} {set x 0}");
}

#[test]
fn guards_name_what_they_test() {
    for (condition, expected) in [
        ("[info exists x]", Some(vec!["x"])),
        ("![info exists ::x]", Some(vec!["x"])),
        ("[info exists ::env(A)]", Some(vec!["env"])),
        ("[info exists opt(x)] && $opt(x)", Some(vec!["opt"])),
        ("[info exists opt($i)]", Some(vec!["opt"])),
        ("[info exists \"opt($i)\"]", Some(vec!["opt"])),
        (
            "[info exists {x}] || [array exists y]",
            Some(vec!["x", "y"]),
        ),
        ("[f [info exists x]]", Some(vec!["x"])),
        // A computed name may be any.
        ("[info exists $n]", None),
        ("[info exists ${n}_x]", None),
        ("[info exists x] && [info exists $n]", None),
        ("[info exists ::${n}(a)]", None),
        ("[info exists {*}$n]", None),
    ] {
        let m = model(&format!("proc p {{n i}} {{if {{{condition}}} {{}}}}"));
        let [guard] = m.scopes[1].guarded.as_slice() else {
            panic!("{condition}: {:?}", m.scopes[1].guarded);
        };
        let tested = guard.tested.as_ref();
        let tested = tested.map(|names| names.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(tested, expected, "{condition}");
        assert_eq!(guard.covers("other"), expected.is_none(), "{condition}");
        assert!(guard.covers("::x") || !tested.is_some_and(|t| t.contains(&"x")));
    }
}

#[test]
fn events_edge_cases() {
    // `global` and `variable` of a qualified name link its tail.
    check_events(
        "proc p {} {global ::a::g; variable ::ns::v}",
        &["0 mention p", "1 link g", "1 link v"],
    );
    // Namespace variables make no events.
    check_events("proc p {} {puts $::x; set ::y 1}", &["0 mention p"]);
    // `lset` reads the list it changes; `${a(b)}` is an element.
    check_events(
        "proc p {} {lset l 0 1; puts ${a(b)}}",
        &["0 mention p", "1 read l", "1 assign l", "1 read a()"],
    );
    // Events are in source order, not run order: the write comes first.
    check_events("set x [expr {$x + 1}]", &["0 assign x", "0 read x"]);
    // An index's substitutions are read too.
    check_events("puts $a($i)", &["0 read a()", "0 read i"]);
    // A method call through `my` or `next` may set variables by name;
    // the method name isn't one.
    check_events(
        "oo::class create C {method m {} {my fill res; next out; return $res}}",
        &["0 mention C", "1 maybe res", "1 maybe out", "1 read res"],
    );
    // Possible writes need an identifier-based name written without
    // substitutions (bare, quoted or braced), and have no shape.
    check_events(
        "foo -opt {a} \"b\" c(1) ::d 1x \"$e\"",
        &["0 maybe a", "0 maybe b", "0 maybe c", "0 read e"],
    );
    // A script that turns out to be data passed to the file's proc only
    // mentions and possibly writes.
    check_events(
        "proc ::a::oo::define {x y} {}\nnamespace eval a {oo::define C {method m {} {set v $w}}}",
        &[
            "1 param x",
            "1 param y",
            "0 mention a",
            "2 maybe C",
            "3 maybe v",
            "3 mention w",
        ],
    );
    // A call of the file's proc that shadows a bundled command leaves its
    // braced words unparsed: they may be scripts the proc runs, so they
    // only mention and possibly write.
    check_events(
        "proc ::a::if {x y} {}\nnamespace eval a {if {$c} {set v $w}}",
        &[
            "1 param x",
            "1 param y",
            "0 mention a",
            "2 mention c",
            "2 maybe v",
            "2 mention w",
        ],
    );
    // Commands in TclOO definition scripts make no events.
    check_events(
        "oo::define C {variable a; method m {} {}}",
        &["0 mention C"],
    );
}

#[test]
fn scope_flags_edge_cases() {
    check_scope("proc p {} {info locals}", 1, "1 proc ::p() dw dr");
    check_scope("proc p {} {array set a $l}", 1, "1 proc ::p() dw dr");
    check_scope("proc p {} {array set a {x 1}}", 1, "1 proc ::p()");
    check_scope("proc p {} {uplevel 1 $s}", 1, "1 proc ::p() dw dr");
    check_scope("proc p {} {uplevel 1 {set x 1}}", 1, "1 proc ::p()");
    check_scope("proc p {v} {puts [set $v]}", 1, "1 proc ::p(v) dr");
    // A link of any name may tie a local to a global others read.
    check_scope("proc p {v} {global $v}", 1, "1 proc ::p(v) dw dr");
    check_scope("proc p {l} {foreach $l {1 2} {}}", 1, "1 proc ::p(l) dw");
    // `source` at the top level reads and writes the file's own globals.
    check_scope("source x.tcl", 0, "0 global");
    // A method of a class the file creates is checked.
    check_scope("oo::class create C {method m {} {}}", 1, "1 method C()");
    // `info exists` guards the command whose expression calls it, also
    // when negated or nested.
    check_scope(
        "proc p {} {while {![info exists x]} {set x 1}; expr {[info exists y] ? $y : 0}}",
        1,
        "1 proc ::p() guarded=2",
    );
    // A different `info` subcommand is no guard.
    check_scope("proc p {} {if {[info level]} {}}", 1, "1 proc ::p()");
}

#[test]
fn classes_with_dynamic_variables_abstain() {
    // A class whose variable declarations plume can't read: its methods may
    // use any name (C1).
    for src in [
        "oo::class create C {variable $v; method m {} {return $x}}",
        "oo::class create C $defs; oo::define C method m {} {return $x}",
        "oo::class create C {method m {} {return $x}}; oo::define C $script",
        "oo::class create C {method m {} {return $x}}; oo::define C variable {*}$vs",
        "oo::class create C {method m {} {return $x}}; oo::define C [list variable x]",
        "oo::class create C {variable {*}$vs; method m {} {return $x}}",
    ] {
        check_scope(src, 1, "1 method C() cd");
    }
    // Literal declarations keep the methods checked.
    check_scope(
        "oo::class create C {variable a; method m {} {return $a}}; oo::define C variable b",
        1,
        "1 method C()",
    );
}

#[test]
fn expanded_variable_names_abstain() {
    // `{*}` where a command plume knows may take a variable name hides the
    // names (C2).
    for (src, scope) in [
        ("proc p {} {global {*}$names; return $x}", "1 proc ::p()"),
        ("proc p {} {variable {*}$names; return $x}", "1 proc ::p()"),
        ("proc p {} {upvar 1 {*}$pairs; return $x}", "1 proc ::p()"),
        (
            "proc p {l} {lassign $l {*}$names; return $x}",
            "1 proc ::p(l)",
        ),
        (
            "proc p {s} {scan $s %d%d {*}$vars; return $x}",
            "1 proc ::p(s)",
        ),
        ("proc p {} {foreach {*}$spec {}; return $x}", "1 proc ::p()"),
        ("proc p {} {catch {foo} {*}$v; return $x}", "1 proc ::p()"),
        (
            "proc p {s} {regexp {a} $s {*}$vars; return $x}",
            "1 proc ::p(s)",
        ),
        ("proc p {} {set {*}$pair; return $x}", "1 proc ::p()"),
        (
            "proc p {} {my variable {*}$names; return $x}",
            "1 proc ::p()",
        ),
    ] {
        check_scope(src, 1, &format!("{scope} dw dr"));
    }
    // A non-literal `my variable` name may be any variable.
    check_scope(
        "oo::class create C {method m {} {foreach v {a b} {my variable $v}; return $a}}",
        1,
        "1 method C() dw",
    );
    // An expansion that can only fill value positions hides no name.
    check_scope(
        "proc p {} {lappend out {*}$items; return $out}",
        1,
        "1 proc ::p()",
    );
    check_scope("proc p {} {exec {*}$cmd}", 1, "1 proc ::p()");
    check_scope("proc p {} {dict set d {*}$keys 1}", 1, "1 proc ::p()");
    check_scope("proc p {} {my run {*}$args}", 1, "1 proc ::p()");
}

#[test]
fn braced_arguments_of_unseen_commands_possibly_write() {
    // A braced argument of a command plume can't see into may be a script
    // it runs here: the writes in it are possible writes (C3).
    check_events(
        "proc p {cells} {foreach_in_collection c $cells {set n [get_object_name $c]}; puts $n}",
        &[
            "0 mention p",
            "1 param cells",
            "1 maybe c",
            "1 read cells",
            "1 maybe n",
            "1 mention c",
            "1 read n",
        ],
    );
    check_events(
        "proc p {} {redirect -variable rpt {set x 1}; puts $x}",
        &["0 mention p", "1 maybe rpt", "1 maybe x", "1 read x"],
    );
    check_events(
        "proc retry {n body} {uplevel 1 $body}\nproc q {} {retry 3 {set r [foo]}; puts $r}",
        &[
            "0 mention retry",
            "1 param n",
            "1 param body",
            "1 read body",
            "0 mention q",
            "2 maybe r",
            "2 read r",
        ],
    );
    // Known commands in it are bound: loop variables, links and writes are
    // possible writes, reads only mention.
    check_events(
        "foo {foreach {a b} $l {}; global g; set y $z; puts w}",
        &[
            "0 maybe a",
            "0 maybe b",
            "0 mention l",
            "0 maybe g",
            "0 maybe y",
            "0 mention z",
            "0 mention w",
        ],
    );
    // Nested braced arguments of unseen commands, and of a signature
    // command whose binding isn't complete.
    check_events("foo {bar {set y 1}}", &["0 maybe y"]);
    check_events(
        "lappend l {*}$x {set y 1}",
        &["0 maybe l", "0 read x", "0 maybe y"],
    );
    check_events(
        "proc p {} {my run {set y 1}; next {set z 1}}",
        &["0 mention p", "1 maybe y", "1 maybe z"],
    );
    // `my` and `next` in it run methods plume can't see into too.
    check_events("foo {my fill res}", &["0 maybe fill", "0 maybe res"]);
    // The events point into the braced text.
    let src = "foo {bar {set y 1}; global g}";
    let ranges: Vec<&str> = model(src)
        .events
        .iter()
        .map(|e| &src[usize::from(e.range.start())..usize::from(e.range.end())])
        .collect();
    assert_eq!(ranges, ["y", "g"]);
    // A braced argument of a complete known command stays data.
    check_events("set t {set y 1}", &["0 assign t"]);
    // Deep nesting stops quietly.
    let deep = format!("{}set z 1{}", "foo {".repeat(300), "}".repeat(300));
    let _ = events(&deep);
}

#[test]
fn file_stat_writes_an_array() {
    check_events(
        "proc p {f} {file stat $f st; file lstat $f ls; return $st(size)}",
        &[
            "0 mention p",
            "1 param f",
            "1 read f",
            "1 write st(*)",
            "1 read f",
            "1 write ls(*)",
            "1 read st()",
        ],
    );
}

#[test]
fn array_subcommands_that_accept_scalars_are_neutral() {
    check_events(
        "proc p {n} {upvar 1 $n v; if {[array exists v]} {parray v} else {puts $v}}",
        &[
            "0 mention p",
            "1 param n",
            "1 read n",
            "1 link v",
            "1 mention v",
            "1 read v(*)",
            "1 read v",
        ],
    );
    check_events(
        "array size x; array names x; array get x; array unset x *; array unset x; array statistics x; array set x {}",
        &[
            "0 mention x",
            "0 mention x",
            "0 mention x",
            "0 mention x",
            "0 unset x",
            "0 read x(*)",
            "0 assign x(*)",
        ],
    );
}

#[test]
fn possible_writes_are_neutral() {
    check_events(
        "get_ports data(3); set data 1",
        &["0 maybe data", "0 assign data"],
    );
}

#[test]
fn non_literal_scripts_abstain() {
    // A script word run here that plume can't read may do anything (I7).
    for (src, scope) in [
        ("proc p {body} {catch $body; return $x}", "1 proc ::p(body)"),
        ("proc p {b} {if 1 $b}", "1 proc ::p(b)"),
        ("proc p {} {if 1 \"set y 1\"}", "1 proc ::p()"),
        ("proc p {l b} {foreach i $l $b}", "1 proc ::p(l,b)"),
        ("proc p {b} {while 1 $b}", "1 proc ::p(b)"),
        ("proc p {b} {time $b}", "1 proc ::p(b)"),
        ("proc p {b} {try $b on error {} {}}", "1 proc ::p(b)"),
        ("proc p {b} {switch $x a $b}", "1 proc ::p(b)"),
        ("proc p {a} {switch $x $a}", "1 proc ::p(a)"),
        ("proc p {} {switch $x {a $b}}", "1 proc ::p()"),
    ] {
        check_scope(src, 1, &format!("{scope} dw dr"));
    }
    // Braced scripts, and a bare command name, are readable.
    check_scope("proc p {} {catch {set x 1}}", 1, "1 proc ::p()");
    check_scope("proc p {} {if {$a} break else continue}", 1, "1 proc ::p()");
    check_scope("proc p {} {switch $x {a - b {puts 1}}}", 1, "1 proc ::p()");
}

#[test]
fn keyed_arrays_stay_checked() {
    // An array element with a substituted index and a literal base (I8).
    check_events(
        "proc p {} {set a($i) 1}",
        &["0 mention p", "1 assign a()", "1 read i"],
    );
    check_scope("proc p {} {set a($i) 1}", 1, "1 proc ::p()");
    check_events(
        "proc p {k} {set a($k) 1; return $a($k)}",
        &[
            "0 mention p",
            "1 param k",
            "1 assign a()",
            "1 read k",
            "1 read a()",
            "1 read k",
        ],
    );
    check_events(
        "proc p {k} {incr a($k); lappend b(x$k) 1; info exists c([f])}",
        &[
            "0 mention p",
            "1 param k",
            "1 assign a()",
            "1 read k",
            "1 assign b()",
            "1 read k",
            "1 exists c",
        ],
    );
    // A base that isn't literal still abstains.
    check_scope("proc p {} {set ${a}($i) 1}", 1, "1 proc ::p() dw");
    check_scope("proc p {} {set a$i 1}", 1, "1 proc ::p() dw");
}

#[test]
fn definite_writes() {
    // `catch`, `lassign` and `gets` always set their variables; the match
    // commands only on a match.
    let m =
        model("proc p {f l s} {catch {foo} r o; lassign $l a b; gets $f line; regexp {x} $s m}");
    let definite: Vec<(&str, bool)> = m
        .events
        .iter()
        .filter(|e| matches!(e.kind, plume_analysis::VarEventKind::Write { .. }))
        .map(|e| (e.name.as_str(), e.definite))
        .collect();
    assert_eq!(
        definite,
        [
            ("r", true),
            ("o", true),
            ("a", true),
            ("b", true),
            ("line", true),
            ("m", false),
        ]
    );
}

#[test]
fn possible_scripts_abstain() {
    // The commands of a possible script set the flags of the scope it may
    // run in, as the file's own commands would (R2-1).
    for (src, scope) in [
        (
            "proc p {} {redirect /dev/null {source cfg.tcl}; return $design}",
            "1 proc ::p() dw dr",
        ),
        (
            "proc p {} {redirect /dev/null {eval $c}; return $x}",
            "1 proc ::p() dw dr",
        ),
        ("proc p {n} {foo {set $n 1}}", "1 proc ::p(n) dw"),
        (
            "proc p {b} {foo {catch $b}; return $x}",
            "1 proc ::p(b) dw dr",
        ),
        (
            "proc p {l} {foo {time {*}$l}; return $x}",
            "1 proc ::p(l) dw dr",
        ),
        (
            "proc p {} {foo {bar {dict with d {}}}}",
            "1 proc ::p() dw dr",
        ),
        ("proc p {} {foo {set x 1; eval {set y 2}}}", "1 proc ::p()"),
    ] {
        check_scope(src, 1, scope);
    }
    let src = "proc redir {x script} {uplevel 1 $script}\nproc q {} {redir x {eval {set design top}}; return $design}";
    check_scope(src, 2, "2 proc ::q()");
    assert!(events(src).contains(&"2 maybe design".to_owned()));
    // A callee that runs a script it computes may run any (see
    // `callees_that_reach_into_the_caller_abstain`).
    let src = "proc redir args {uplevel 1 [lindex $args end]}\nproc q {} {redir x {eval {set design top}}; return $design}";
    check_scope(src, 2, "2 proc ::q() dw dr");
    assert!(events(src).contains(&"2 maybe design".to_owned()));
}

#[test]
fn non_literal_class_names_abstain() {
    // A definition command that may declare variables for a class plume
    // can't name marks every class it may be (R2-2).
    for src in [
        "oo::class create C {method m {} {return $x}; method put {} {set x 5}}; set cls C; oo::define $cls variable x",
        "oo::class create C {method m {} {return $x}}; oo::define $cls {variable x}",
        "oo::class create C {method m {} {return $x}}; oo::define {*}$args",
        "oo::class create C {method m {} {return $x}}; namespace eval $n {oo::define C variable x}",
        "oo::class create C {method m {} {return $x}}; namespace eval ns {oo::define C variable x}",
    ] {
        check_scope(src, 1, "1 method C() cd");
    }
    // A definition that declares no variable, or a class it can't be.
    check_scope(
        "oo::class create C {method m {} {return $x}}; oo::define $cls method n {} {}",
        1,
        "1 method C()",
    );
    check_scope(
        "oo::class create C {method m {} {return $x}}; namespace eval ns {oo::define D variable x}",
        1,
        "1 method C()",
    );
    check_scope(
        "namespace eval ns {oo::class create C {method m {} {return $x}}; oo::define C variable x}",
        2,
        "2 method ns::C()",
    );
}

#[test]
fn stopped_bindings_abstain() {
    // A binding that stopped may hide a variable name or a script run here
    // in a word that isn't literal or is expanded (R2-3).
    for (src, scope) in [
        (
            "proc p {o s} {set n m; regsub $o {a} $s b $n; return $m}",
            "1 proc ::p(o,s)",
        ),
        ("proc q {e} {if 0 {break} $e; return $y}", "1 proc ::q(e)"),
        ("proc p {l} {time {*}$l; return $y}", "1 proc ::p(l)"),
        ("proc p {l} {while 1 {*}$l; return $y}", "1 proc ::p(l)"),
    ] {
        check_scope(src, 1, &format!("{scope} dw dr"));
    }
    // Commands that can't hide one, and `after`, whose scripts run at the
    // global level.
    check_scope("proc p {o l} {lsort $o $l}", 1, "1 proc ::p(o,l)");
    check_scope("proc p {ms c} {after $ms $c}", 1, "1 proc ::p(ms,c)");
    check_scope("proc p {re s} {regexp $re $s -> m}", 1, "1 proc ::p(re,s)");
}

#[test]
fn opt_parsers_set_the_callers_variables() {
    // `tcl::OptKeyParse` and `tcl::OptParse` set the variables a registered
    // description names; `tcl::OptProcArgGiven` reads the caller's `Args`
    // (safe.tcl's `interpCreate` and `interpConfigure`).
    check_scope(
        "proc p {args} {set Args [::tcl::OptKeyParse k $args]; return $slave}",
        1,
        "1 proc ::p(args) dw",
    );
    check_scope(
        "proc p {args} {tcl::OptParse {{-x}} $args; return $x}",
        1,
        "1 proc ::p(args) dw",
    );
    check_scope("proc p {} {tcl::OptProcArgGiven -x}", 1, "1 proc ::p() dr");
}

/// Check the scope line of the proc `::p`, without its id.
#[track_caller]
fn check_p(src: &str, expected: &str) {
    let scopes = scopes(src);
    let line = scopes
        .iter()
        .filter_map(|l| l.split_once(' ').map(|(_, kind)| kind))
        .find(|kind| kind.starts_with("proc ::p("));
    assert_eq!(line, Some(expected), "src: {src:?}");
}

#[test]
fn callees_that_reach_into_the_caller_abstain() {
    // The callee links or runs code in its caller by names the call
    // doesn't show (safe.tcl's `InterpStatics`: `foreach v {Args ...}
    // {upvar $v $v}`).
    for src in [
        "proc q {} {upvar 1 x x; set x 1}\nproc p {} {q; return $x}",
        "proc q {} {foreach v {a b} {upvar $v $v}}\nproc p {} {q}",
        "proc q {} {upvar x y}\nproc p {} {q}",
        "proc q {l} {upvar $l x y}\nproc p {} {q 1}",
        "proc q {} {uplevel 1 {set x 1}}\nproc p {} {q}",
        "proc q {} {uplevel [list set x 1]}\nproc p {} {q}",
        "proc q {} {upvar #1 x x}\nproc p {} {q}",
    ] {
        check_p(src, "proc ::p() dw dr");
    }
    // Global variables, and names or scripts the call passes: a bare word
    // is a possible write, a braced word a possible script.
    for src in [
        "proc q {} {upvar #0 x x}\nproc p {} {q}",
        "proc q {} {uplevel #0 {set x 1}}\nproc p {} {q}",
        "proc q {n} {upvar 1 $n v; set v 1}\nproc p {} {q res; return $res}",
        "proc q {n} {upvar $n v}\nproc p {} {q res}",
        "proc q {b} {uplevel 1 $b}\nproc p {} {q {set x 1}; return $x}",
        "proc q {} {}\nproc p {} {q}",
    ] {
        check_p(src, "proc ::p()");
    }
    // A name or script the call computes may be any.
    check_p(
        "proc q {n} {upvar 1 $n v; set v 1}\nproc p {vn} {q $vn}",
        "proc ::p(vn) dw dr",
    );
    check_p(
        "proc q {b} {uplevel 1 $b}\nproc p {s} {q \"set $s 1\"}",
        "proc ::p(s) dw dr",
    );
    // Two levels up: `q` reaches the caller of `r`, which is `p`.
    check_p(
        "proc q {} {upvar 2 x x}\nproc r {} {q}\nproc p {} {r}",
        "proc ::p() dw dr",
    );
    check_p(
        "proc q {} {upvar 1 x x}\nproc r {} {q}\nproc p {} {r}",
        "proc ::p()",
    );
}

/// What a callee passes on of its own callee's reach, and what `tailcall`
/// and `eval` reach.
#[test]
fn reach_through_calls_tailcall_and_eval() {
    // A proc that passes on a script it gets passes on the reach: the script
    // may hold another `uplevel`. One that passes on a name doesn't, since
    // `q` links a variable of `r`'s frame (tclsh 8.6 runs both).
    for (q, flags) in [
        ("uplevel 1 $n", " dw dr"),
        ("eval $n", " dw dr"),
        ("tailcall {*}$n", " dw dr"),
        ("upvar 1 $n v", ""),
        ("upvar 1 $n v; uplevel 1 $n", " dw dr"),
    ] {
        check_p(
            &format!("proc q {{n}} {{{q}}}\nproc r {{m}} {{q $m}}\nproc p {{vn}} {{r $vn}}"),
            &format!("proc ::p(vn){flags}"),
        );
    }
    // What a `tailcall` runs has the caller's frame.
    for (q, flags) in [
        ("tailcall set x 1", " dw dr"),
        ("tailcall upvar 1 x y", " dw dr"),
        ("tailcall dict with d {}", " dw dr"),
        ("tailcall expr {$x}", " dw dr"),
        ("tailcall $c", " dw dr"),
        ("tailcall string length x", ""),
        ("tailcall uplevel #0 {set x 1}", ""),
        ("tailcall unknown_cmd", ""),
        ("tailcall", ""),
        ("eval {set x 1}", ""),
        ("eval set x 1", ""),
        ("eval $s", " dw dr"),
        ("eval [list set x 1]", " dw dr"),
    ] {
        check_p(
            &format!("proc q {{}} {{{q}}}\nproc p {{}} {{q}}"),
            &format!("proc ::p(){flags}"),
        );
    }
    // The whole reach of the proc a `tailcall` names, and by its arguments
    // only when they are the caller's.
    for (src, flags) in [
        (
            "proc s {} {uplevel 2 {set x 1}}\nproc q {} {tailcall s}\nproc r {} {q}",
            " dw dr",
        ),
        (
            "proc s {} {uplevel 1 {set x 1}}\nproc q {} {tailcall s}\nproc r {} {q}",
            "",
        ),
        (
            "proc s {} {uplevel 1 {set x 1}}\nproc r {} {tailcall s}",
            " dw dr",
        ),
        (
            "proc s {n} {upvar 1 $n v}\nproc r {} {tailcall s x}",
            " dw dr",
        ),
        (
            "proc s {n} {upvar 1 $n v}\nproc r {{n x}} {tailcall s $n}",
            "",
        ),
    ] {
        check_p(
            &format!("{src}\nproc p {{}} {{r}}"),
            &format!("proc ::p(){flags}"),
        );
    }
}

#[test]
fn lambdas_that_reach_into_their_scope_abstain() {
    // A lambda reaches the scope that applies it, taken to be the one it's
    // written in.
    for src in [
        "proc p {} {set z 1; apply {{} {upvar 1 z q; puts $q}}}",
        "proc p {} {apply {{n} {upvar 1 $n v; set v 1}} res; return $res}",
        "proc p {} {apply {{} {uplevel 1 {set x 1}}}; return $x}",
    ] {
        check_p(src, "proc ::p() dw dr");
    }
    // Two levels up from the lambda is the caller of `p`.
    check_p(
        "proc p {} {apply {{} {upvar 2 x x}}}\nproc r {} {p}",
        "proc ::p() dw dr",
    );
    let scopes = scopes("proc p {} {apply {{} {upvar 2 x x}}}\nproc r {} {p}");
    assert!(
        scopes.iter().any(|l| l.ends_with(" proc ::r() dw dr")),
        "{scopes:?}"
    );
    check_p(
        "proc p {} {apply {{} {upvar #0 z q; puts $q}}}",
        "proc ::p()",
    );
}

#[test]
fn links_of_dynamic_names_may_be_read_elsewhere() {
    // `variable $token` may link any local name to a namespace variable
    // that outlives the proc, so no write can be proven unread
    // (http-2.9.8.tm's `set tk ...` after `variable $token`).
    check_scope(
        "proc p {t} {variable $t; set tk 1}",
        1,
        "1 proc ::p(t) dw dr",
    );
    check_scope("proc p {t} {upvar 1 x $t}", 1, "1 proc ::p(t) dw dr");
    // The local name of `upvar 0 $t state` is literal.
    check_scope("proc p {t} {upvar 0 $t state}", 1, "1 proc ::p(t)");
}

#[test]
fn qualified_links_with_substituted_namespaces() {
    // `variable [namespace parent]::outData` links the local `outData`
    // (tcltest's `Replace::puts`).
    check_events(
        "proc p {} {variable [namespace parent]::outData; append outData x}",
        &[
            "0 mention p",
            "1 link outData",
            "1 assign outData",
            "1 mention x",
        ],
    );
    check_scope(
        "proc p {} {variable [namespace parent]::outData}",
        1,
        "1 proc ::p()",
    );
    check_events(
        "proc p {ns} {global ${ns}::g \"${ns}::h\"}",
        &[
            "0 mention p",
            "1 param ns",
            "1 read ns",
            "1 link g",
            "1 link h",
            "1 read ns",
        ],
    );
    // A substituted tail is no literal name.
    check_scope("proc p {n} {variable ::ns::$n}", 1, "1 proc ::p(n) dw dr");
}

#[test]
fn used_results_of_assignments_mention() {
    // `dict set fieldSet month [incr fieldCount]` uses the counter's value
    // (clock.tcl's `ParseClockScanFormat`).
    check_events(
        "proc p {} {puts [incr n]}",
        &["0 mention p", "1 assign n", "1 mention n"],
    );
    // Only the result of the substitution's last command is used.
    check_events(
        "proc p {} {puts [set a 1; set b 2]}",
        &["0 mention p", "1 assign a", "1 assign b", "1 mention b"],
    );
    // A command's own result is no use.
    check_events("proc p {} {incr n}", &["0 mention p", "1 assign n"]);
}

#[test]
fn quoted_and_braced_names_count_like_bare_words() {
    // A quoted word without substitutions or a braced word names a
    // variable as a bare word does: for commands plume can't see into,
    // calls of the file's procs and possible scripts.
    check_events(
        "proc p {} {my_cmd \"res\" {out}}",
        &["0 mention p", "1 maybe res", "1 maybe out"],
    );
    check_events(
        "proc p {} {redirect -variable \"rpt\" {report_timing}}",
        &["0 mention p", "1 maybe rpt", "1 maybe report_timing"],
    );
    check_events(
        "proc q {n} {upvar 1 $n v; set v 1}\nproc p {} {q \"res\"; q {r2}}",
        &[
            "0 mention q",
            "1 param n",
            "1 read n",
            "1 link v",
            "1 assign v",
            "0 mention p",
            "2 maybe res",
            "2 maybe r2",
        ],
    );
    check_p(
        "proc q {n} {upvar 1 $n v; set v 1}\nproc p {} {q \"res\"}",
        "proc ::p()",
    );
    check_events("proc p {} {foo {bar \"x\"}}", &["0 mention p", "1 maybe x"]);
    // A signature command's value words mention them too.
    check_events(
        "proc p {} {puts \"x\"; puts {y}}",
        &["0 mention p", "1 mention x", "1 mention y"],
    );
}

#[test]
fn map_bodies_use_their_last_result() {
    // The last command of an `lmap` or `dict map` body makes the mapped
    // value.
    check_events(
        "proc p {l d} {lmap x $l {incr i}; dict map {k v} $d {set n 1; incr j}}",
        &[
            "0 mention p",
            "1 param l",
            "1 param d",
            "1 write? x",
            "1 read l",
            "1 assign i",
            "1 mention i",
            "1 write? k",
            "1 write? v",
            "1 read d",
            "1 assign n",
            "1 assign j",
            "1 mention j",
        ],
    );
    // Other loop bodies don't.
    check_events(
        "proc p {l} {foreach x $l {incr i}}",
        &[
            "0 mention p",
            "1 param l",
            "1 write? x",
            "1 read l",
            "1 assign i",
        ],
    );
}

#[test]
fn array_unset_without_a_pattern_unsets() {
    // `array unset a` deletes the variable; with a pattern, only elements.
    check_events(
        "proc p {} {array unset a; array unset b x*}",
        &["0 mention p", "1 unset a", "1 mention b"],
    );
}

#[test]
fn branches_that_all_write_make_a_definite_write() {
    // Each body's top-level write, then the `if`'s own (at its end).
    check_events(
        "proc p {c} {if {$c} {set x 1} else {set x 2}; return $x}",
        &[
            "0 mention p",
            "1 param c",
            "1 read c",
            "1 assign x",
            "1 assign x",
            "1 assign x",
            "1 read x",
        ],
    );
    check_events(
        "proc p {s} {switch $s {a {set x 1} default {set x 2}}}",
        &[
            "0 mention p",
            "1 param s",
            "1 read s",
            "1 assign x",
            "1 assign x",
            "1 assign x",
        ],
    );
    check_events(
        "proc p {s} {switch -- $s a - b {gets stdin x} default {set x 2}}",
        &[
            "0 mention p",
            "1 param s",
            "1 read s",
            "1 mention a",
            "1 mention b",
            "1 mention stdin",
            "1 write x",
            "1 mention default",
            "1 assign x",
            "1 write x",
        ],
    );
    // A nested one counts for the outer one.
    check_events(
        "proc p {a b} {if {$a} {if {$b} {set x 1} {set x 2}} else {set x 3}}",
        &[
            "0 mention p",
            "1 param a",
            "1 param b",
            "1 read a",
            "1 read b",
            "1 assign x",
            "1 assign x",
            "1 assign x",
            "1 assign x",
            "1 assign x",
        ],
    );
    // No `else` or `default`, a body without the write, a nested or
    // possible write: nothing more.
    for src in [
        "proc p {c} {if {$c} {set x 1}}",
        "proc p {c} {if {$c} {set x 1} elseif {$c > 1} {set x 2}}",
        "proc p {c} {if {$c} {set x 1} else {set y 2}}",
        "proc p {c} {if {$c} {set x 1} else {foreach x {1} {}}}",
        "proc p {c} {if {$c} {set x 1} else {while 1 {set x 2}}}",
        "proc p {c} {if {$c} {set x 1} else {my_cmd x}}",
        "proc p {s} {switch $s {a {set x 1} b {set x 2}}}",
        "proc p {s} {switch $s {default {set x 1} a {set x 2}}}",
    ] {
        let writes = events(src)
            .iter()
            .filter(|e| e.ends_with(" x") && !e.contains("maybe"))
            .count();
        let bodies_with_x = src.matches("set x").count() + src.matches("foreach x").count();
        assert_eq!(writes, bodies_with_x, "src: {src:?}");
    }
}

#[test]
fn paths_that_leave_need_no_write() {
    // The write at the end of the command, counted by where it is.
    let end_writes = |src: &str| -> Vec<String> {
        let m = model(src);
        m.events
            .iter()
            .filter(|e| e.range.is_empty())
            .map(|e| e.name.clone())
            .collect()
    };
    let cases: &[(&str, &[&str])] = &[
        ("proc p {c} {if {$c} {set x 1} else {error bad}}", &["x"]),
        ("proc p {c} {if {$c} {set x 1} else return}", &["x"]),
        (
            "proc p {c} {if {$c} {set x 1} elseif {$c > 1} {break} else {set x 2}}",
            &["x"],
        ),
        (
            "proc p {s} {switch $s {a {set x 1} default {return -code error}}}",
            &["x"],
        ),
        // A `catch` whose failure leaves, and a `try` whose handlers do.
        (
            "proc p {} {if {[catch {set r [open f]} m]} {return $m}}",
            &["r"],
        ),
        (
            "proc p {} {try {set e 1} on error m {return} trap X {} - on ok {} {break}}",
            &["e"],
        ),
        (
            "proc p {} {try {set e 1} on error m {puts $m} finally {set d 1}}",
            &["d"],
        ),
        ("proc p {} {try {set e 1} finally {set d 1}}", &["e", "d"]),
        // A failed match that leaves (`->` is a variable too).
        (
            "proc p {v} {if {![regexp {(a)} $v -> l]} {error bad}}",
            &["->", "l"],
        ),
        ("proc p {v} {if {![regexp {(a)} $v -> l]} {puts no}}", &[]),
        // safe.tcl: what a failed match leaves unset, the body sets.
        (
            "proc p {v} {if {![regexp {(a)} $v -> l]} {set l x}}",
            &["l"],
        ),
        (
            "proc p {v} {if {![regexp {(a)} $v -> l]} {set l x} else {set m 1}}",
            &["l"],
        ),
        ("proc p {v} {if {[regexp {(a)} $v -> l]} {error bad}}", &[]),
        // A `scan` that fails part way sets only some of its variables, and
        // its count is true anyway.
        ("proc p {v} {if {![scan $v %d%d a b]} {error bad}}", &[]),
        (
            "proc p {v} {if {![binary scan $v cc a b]} {error bad}}",
            &[],
        ),
        // A handler or a body that falls through, a condition that isn't
        // only the catch, a nested write.
        ("proc p {} {try {set e 1} on error m {puts $m}}", &[]),
        ("proc p {} {if {[catch {set r 1}]} {puts no}}", &[]),
        ("proc p {} {if {[catch {set r 1}] || 0} {return}}", &[]),
        ("proc p {c} {if {[catch {if $c {set r 1}}]} {return}}", &[]),
        // `if 1` runs its body, so both commands write `r`.
        (
            "proc p {} {if {[catch {if 1 {set r 1}}]} {return}}",
            &["r", "r"],
        ),
        ("proc p {c} {if {$c} {return} else {return}}", &[]),
    ];
    for (src, expected) in cases {
        assert_eq!(end_writes(src), *expected, "src: {src:?}");
    }
    // Branches that only may write make a possible write.
    check_events(
        "proc p {c} {if {$c} {my_set x} else {set x 1}}",
        &[
            "0 mention p",
            "1 param c",
            "1 read c",
            "1 maybe x",
            "1 assign x",
            "1 maybe x",
        ],
    );
}

/// The commands of possible scripts, at any depth, with those of the
/// scripts nested in bundled commands there: the file's command that holds
/// the outermost script, the command's text and its command path.
#[test]
fn commands_of_possible_scripts() {
    let src = "proc helper {} {}\nset a 1\nfic p {1} {if {$p} {fic q {2} {upvar 1 x y}}; helper z; proc::none}\n";
    let m = model(src);
    let mut found: Vec<_> = m
        .possible_commands
        .iter()
        .map(|c| {
            let holder = m.commands[c.holder].name.as_deref();
            (c.range, holder, &src[c.range], c.path.join(" "))
        })
        .collect();
    found.sort_by_key(|f| f.0.start());
    let found: Vec<_> = found
        .iter()
        .map(|(_, holder, text, path)| (holder.unwrap_or("?"), *text, path.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            ("fic", "1", ""),
            ("fic", "if {$p} {fic q {2} {upvar 1 x y}}", "if"),
            ("fic", "fic q {2} {upvar 1 x y}", ""),
            ("fic", "2", ""),
            ("fic", "upvar 1 x y", "upvar"),
            ("fic", "helper z", ""),
            ("fic", "proc::none", ""),
        ]
    );
}

/// Why scope `id` may create, and may read, variables plume can't see: a
/// command as the line it starts on and its first word.
#[track_caller]
fn check_causes(src: &str, id: usize, writes: &str, reads: &str) {
    let model = model(src);
    let cause = |cause: Option<Cause>| match cause {
        None => String::new(),
        Some(Cause::Params) => "params".to_owned(),
        Some(Cause::NoClass) => "no class".to_owned(),
        Some(Cause::Command(id)) => {
            let command = &model.commands[id];
            let start = usize::from(command.node.text_range().start());
            let line = src[..start].matches('\n').count() + 1;
            format!("{line} {}", command.words[0].text())
        }
    };
    let scope = &model.scopes[id];
    assert_eq!(cause(scope.dynamic_writes), writes, "writes: {src:?}");
    assert_eq!(cause(scope.dynamic_reads), reads, "reads: {src:?}");
}

#[test]
fn causes() {
    check_causes("proc p {} {set x 1}", 1, "", "");
    check_causes(
        "proc p {} {\n    eval $c\n    eval $d\n}",
        1,
        "2 eval",
        "2 eval",
    );
    // Each flag has a cause of its own.
    check_causes(
        "proc p {n} {\n    set $n 1\n    subst $n\n    eval $n\n}",
        1,
        "2 set",
        "3 subst",
    );
    // A command in another's script.
    check_causes(
        "proc p {n} {\n    if 1 {\n        set $n 1\n    }\n}",
        1,
        "3 set",
        "",
    );
    // A script that may run in the scope, by the command that holds it.
    check_causes(
        "proc p {} {\n    frob {\n        eval $c\n    }\n}",
        1,
        "2 frob",
        "2 frob",
    );
    // A call of a proc that reaches its caller, though it stands before the
    // commands that are looked at first.
    check_causes(
        "proc up {s} {uplevel 1 $s}\nproc p {s} {\n    up $s\n    eval $s\n}",
        2,
        "3 up",
        "3 up",
    );
    check_causes(
        "proc up {s} {uplevel 1 $s}\nproc p {s} {\n    frob {up $s}\n}",
        2,
        "3 frob",
        "3 frob",
    );
    // A lambda that reaches the scope that applies it.
    check_causes(
        "proc p {s} {\n    apply {{s} {uplevel 1 $s}} $s\n}",
        1,
        "2 apply",
        "2 apply",
    );
    // What holds for the whole scope goes before its commands.
    check_causes("proc p $a {\n    eval $c\n}", 1, "params", "params");
    check_causes(
        "oo::class create $c {\n    method m {} {\n        eval $c\n    }\n}",
        1,
        "no class",
        "no class",
    );
}

/// The events of names that start with `::`, which are in no scope's list.
#[test]
fn qualified_events() {
    for (src, expected) in [
        ("puts $::a\nputs ${::b}", &["0 read ::a", "0 read ::b"][..]),
        (
            "puts $::a(1); puts $::a($i)",
            &["0 read ::a()", "0 read ::a()"],
        ),
        ("proc p {} {puts $::ns::a}", &["1 read ::ns::a"]),
        ("set ::a 1\nunset ::a", &["0 assign ::a", "0 unset ::a"]),
        ("array set ::a {x 1}", &["0 assign ::a(*)"]),
        ("foreach {x ::y} $l {}", &["0 write? ::y"]),
        (
            "if {[info exists ::a]} {expr {$::a}}",
            &["0 exists ::a", "0 read ::a"],
        ),
        // Source order, though the inner command is looked at later.
        (
            "set ::a [set ::b]\nset ::c 1",
            &[
                "0 assign ::a",
                "0 read ::b",
                "0 mention ::b",
                "0 assign ::c",
            ],
        ),
        // A command plume can't see into, a relative name, no name, and the
        // commands that link the local of the tail.
        ("frob ::a", &[]),
        ("set ns::a 1; puts $ns::b", &[]),
        ("set :: 1", &[]),
        ("proc p {} {global ::a; variable ::ns::b}", &[]),
    ] {
        let model = model(src);
        assert_eq!(described(&model.qualified_events), expected, "{src}");
        let local = model.events.iter().any(|e| e.name.starts_with("::"));
        assert!(!local, "{src}");
    }
}
