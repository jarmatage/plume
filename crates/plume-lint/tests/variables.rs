//! The variable rules: unknown and unused variables, unused parameters, and
//! variables used as both an array and a scalar.

mod common;

use common::{diagnostics, options_with, position, rule_findings};
use plume_lint::{LintOptions, Mode, RuleSet};

#[track_caller]
fn check(rule: &str, src: &str, expected: &[&str]) {
    assert_eq!(rule_findings(src, rule), expected, "src: {src:?}");
}

#[track_caller]
fn clean(rule: &str, sources: &[&str]) {
    for src in sources {
        check(rule, src, &[]);
    }
}

#[test]
fn unknown_variables() {
    const R: &str = "unknown-variable";
    check(
        R,
        "proc p {} {\n    puts $x\n}\n",
        &["2:10 can't read \"x\": no such variable"],
    );
    check(
        R,
        "proc p {} {return $env(HOME)}\n",
        &["1:19 can't read \"env\": no such variable"],
    );
    check(
        R,
        "proc p {} {set y [lindex $l 0]}\n",
        &["1:26 can't read \"l\": no such variable"],
    );
    check(
        R,
        "oo::class create C {\n    variable v\n    method m {} {return $v$w}\n}\n",
        &["3:27 can't read \"w\": no such variable"],
    );
    check(
        R,
        "apply {{} {return $q}}\n",
        &["1:19 can't read \"q\": no such variable"],
    );
}

#[test]
fn unknown_variables_abstain() {
    clean(
        "unknown-variable",
        &[
            "proc p {a} {return $a}\n",
            "proc p {} {global g; return $g}\n",
            "proc p {} {redirect -variable r {x}; return $r}\n",
            "proc p {} {if {[info exists x]} {return $x}}\n",
            "proc p {n} {upvar 1 $n v; return $v}\n",
            "proc p {} {eval $c; return $x}\n",
            "proc p {} {return $::env(HOME)}\n",
            "puts $x\n",
            "proc p {} {foreach x {1 2} {}; return $x}\n",
            "oo::define C method m {} {return $w}\n",
            "proc p {} {my_unknown_cmd x; return $x}\n",
            "proc p {} {setit x; return $x}\nproc setit {n} {upvar 1 $n v; set v 1}\n",
            "proc p {} {lappend l a; return $l}\n",
            "proc p {} {catch {foo} err; return $err}\n",
            "proc p {} {uplevel 1 {puts $zz}}\n",
            "proc p {} {set $n 1}\n",
            "proc p args {return $args}\n",
            "tcl::OptProc p {{-x}} {return $x}\n",
            "namespace eval ns {variable a; proc q {} {variable a; return $a}}\n",
        ],
    );
}

/// `info exists` speaks for the variables it names, and in a proc for no other.
#[test]
fn info_exists_guards_what_it_tests() {
    const R: &str = "unknown-variable";
    for body in [
        "if {[info exists ::env(A)]} {puts $clock_perod}",
        "if {[info exists x]} {} else {puts $clock_perod}",
        "if {[array exists x]} {puts $x(a)$clock_perod}",
        "puts [expr {[info exists x] ? $clock_perod : 0}]",
    ] {
        let src = format!("proc p {{clock_period}} {{{body}}}\n");
        let at = src.find("$clock_perod").unwrap() + 1;
        check(
            R,
            &src,
            &[&format!(
                "1:{at} can't read \"clock_perod\": no such variable"
            )],
        );
    }
    clean(
        R,
        &[
            "proc p {} {if {[info exists clock_perod]} {puts $clock_perod}}\n",
            "proc p {n} {if {[info exists $n]} {puts $clock_perod}}\n",
            "proc p {} {if {[info exists x] && [info exists y]} {puts $x$y}}\n",
            "proc p {i} {if {[info exists opt($i)]} {puts $opt($i)}}\n",
            "proc p {} {if {[info exists opt(a)]} {parray opt; puts $opt(b)}}\n",
            "proc p {} {if {[info exists x]} {if {$x} {puts [list $x]}}}\n",
            // A command plume doesn't know may set both.
            "proc p {args} {parse_args $args; if {[info exists x]} {puts $x$padding}}\n",
            "proc p {parser args} {$parser $args; if {[info exists x]} {puts $x$padding}}\n",
        ],
    );
    // Not when the body sets what is tested, or the call comes later.
    for body in [
        "my_tool a; if {[info exists ::env(A)]} {puts $clock_perod}",
        "my_tool a; set y 1; if {[info exists y]} {puts $clock_perod}",
        "if {[info exists x]} {my_tool a; puts $clock_perod}",
    ] {
        let src = format!("proc p {{}} {{{body}}}\n");
        let at = src.find("$clock_perod").unwrap() + 1;
        let finding = format!("1:{at} can't read \"clock_perod\": no such variable");
        check(R, &src, &[&finding]);
    }
    // Even then a slip shows, and a read that no `info exists` is around.
    check(
        R,
        "proc p {clock_period} {my_tool a; if {[info exists x]} {puts $clock_perod}}\n",
        &["1:62 can't read \"clock_perod\": no such variable; did you mean \"clock_period\"?"],
    );
    check(
        R,
        "proc p {} {my_tool a; puts $clock_perod}\n",
        &["1:28 can't read \"clock_perod\": no such variable"],
    );
}

/// Bodies in which plume can't see every variable.
#[test]
fn misspelled_variables_of_unseen_scopes() {
    const R: &str = "unknown-variable";
    for src in [
        "proc p {s clock_period} {eval $s; puts $clock_perod}\n",
        "proc p {f} {set clock_period 2; source $f; puts $clock_perod}\n",
        "proc p {} {global clock_period; uplevel 1 $x; puts $clock_perod}\n",
        "proc p {n} {upvar 1 $n clock_period; info locals; puts $clock_perod}\n",
        // A call of a proc that reaches its caller.
        "proc set_up {n} {upvar 1 $n v; uplevel 1 {set other 1}}\nproc p {clock_period} {set_up x; puts $clock_perod}\n",
        // Another name is tested, and another one set in a caller.
        "proc p {s clock_period} {eval $s; if {[info exists x]} {puts $clock_perod}}\n",
        "oo::class create C {method m {clock_period} {info locals; puts $clock_perod}}\n",
        "apply {{s clock_period} {eval $s; puts $clock_perod}} a b\n",
        // A computed name is one of many.
        "proc p {n clock_period} {set $n 1; puts $clock_perod}\n",
        "proc p {d clock_period} {dict with d {}; puts $clock_perod}\n",
    ] {
        let at = common::position(src, src.find("$clock_perod").unwrap().try_into().unwrap());
        let finding = format!(
            "{at} can't read \"clock_perod\": no such variable; did you mean \"clock_period\"?"
        );
        check(R, src, &[&finding]);
    }
    clean(
        R,
        &[
            // Named elsewhere in the file, tested, caught, or another
            // interpreter's.
            "proc p {s clock_period} {eval $s; puts $clock_perod; puts $clock_perod}\n",
            "proc set_up {} {uplevel 1 {set clock_perod 1}}\nproc p {clock_period} {set_up; puts $clock_perod}\n",
            "proc p {s clock_period} {eval $s; if {[info exists clock_perod]} {puts $clock_perod}}\n",
            "proc p {s n clock_period} {eval $s; if {[info exists $n]} {puts $clock_perod}}\n",
            "proc p {s clock_period} {eval $s; catch {puts $clock_perod}}\n",
            "proc p {s clock_period} {eval $s; my_tool clock_perod; puts $clock_perod}\n",
            // The keys of a dictionary.
            "proc p {d clock_period} {dict with d {puts $clock_perod}}\n",
            "proc p {d clock_period} {dict with d {if {1} {puts $clock_perod}}}\n",
            // Not a slip, or not of a variable the body has.
            "proc p {s} {eval $s; puts $clock_perod}\n",
            "proc q {clock_period} {puts $clock_period}\nproc p {s} {eval $s; puts $clock_perod}\n",
            "proc p {s corners} {eval $s; puts $corner}\n",
            "proc p {s max_slack} {eval $s; puts $max_stack}\n",
            "proc p {s} {eval $s; puts $clock_perod; set clock_period 1}\n",
            // Tcl's own, which the script may link.
            "proc p {s tcl_versoin} {eval $s; puts $tcl_version}\n",
            // A class plume can't see may declare it.
            "oo::define C method m {s clock_period} {eval $s; puts $clock_perod}\n",
            "oo::class create C {variable clock_perod; method m {s clock_period} {eval $s; puts $clock_perod}}\n",
        ],
    );
}

/// Global and namespace code of a file on its own: only a name that is all
/// but one the file sets is reported.
#[test]
fn misspelled_top_level_variables() {
    const R: &str = "unknown-variable";
    let finding = |at: &str, name: &str, meant: &str| {
        format!("{at} can't read \"{name}\": no such variable; did you mean \"{meant}\"?")
    };
    for (src, at, name, meant) in [
        (
            "set clock_period 2.0\nputs $clock_perod\n",
            "2:6",
            "clock_perod",
            "clock_period",
        ),
        // Whatever a computed `source`, a read plume can't follow or an
        // unknown command does.
        (
            "source $::env(SETUP)\nset clock_period 2.0\neval $cmd\ncreate_clock -period $clock_peroid clk\n",
            "4:22",
            "clock_peroid",
            "clock_period",
        ),
        (
            "set clock_period 2.0\nputs [expr {$clokc_period * 2}]\n",
            "2:13",
            "clokc_period",
            "clock_period",
        ),
        (
            "foreach corner {ss ff} {\n    puts $conrer\n}\n",
            "2:10",
            "conrer",
            "corner",
        ),
        (
            "set options(-a) 1\nputs $optoins(-a)\n",
            "2:6",
            "optoins",
            "options",
        ),
        (
            "namespace eval flow {\n    variable design top\n    puts $desing\n}\n",
            "3:10",
            "desing",
            "design",
        ),
        (
            "set coreMargin 2\nputs ${coreMargn}\n",
            "2:6",
            "coreMargn",
            "coreMargin",
        ),
        // A test of another name says nothing of this one.
        (
            "set clock_period 2\nif {[info exists x]} {puts $clock_perod}\n",
            "2:28",
            "clock_perod",
            "clock_period",
        ),
        // Names made of other pieces.
        (
            "set clock_period 2\nset run_$x 1\nset ${x}_dir 1\nputs $clock_perod\n",
            "4:6",
            "clock_perod",
            "clock_period",
        ),
    ] {
        check(R, src, &[&finding(at, name, meant)]);
    }
}

/// Slips in short parts and at the ends of a part, and files that set
/// variables by computed names.
#[test]
fn misspelled_short_top_level_variables() {
    for (src, at, name, meant) in [
        // Short parts, the ends of a part, and the border of two.
        (
            "set sdc_file a\nputs $sdc_fil\n",
            "2:6",
            "sdc_fil",
            "sdc_file",
        ),
        ("set dbu 1\nputs $dbbu\n", "2:6", "dbbu", "dbu"),
        ("set abc_rw a\nputs $abc_rrw\n", "2:6", "abc_rrw", "abc_rw"),
        (
            "set final_filepath a\nputs $final_ilepath\n",
            "2:6",
            "final_ilepath",
            "final_filepath",
        ),
        (
            "set synth_full_args a\nputs $synthf_ull_args\n",
            "2:6",
            "synthf_ull_args",
            "synth_full_args",
        ),
        (
            "set clock_period 2\nputs $clock__period\n",
            "2:6",
            "clock__period",
            "clock_period",
        ),
        (
            "set cap_pins 2\nputs $cap_pinss\n",
            "2:6",
            "cap_pinss",
            "cap_pins",
        ),
        // The second value is read from a variable that the first one set.
        (
            "set sdc_file a\nset sdc_file $sdc_fil\n",
            "2:14",
            "sdc_fil",
            "sdc_file",
        ),
        // A computed name is one of many.
        (
            "set clock_period 2\nforeach {k v} $cfg {set $k $v}\nputs $clock_perod\n",
            "3:6",
            "clock_perod",
            "clock_period",
        ),
        (
            "set clock_period 2\nproc load_cfg {k v} {uplevel #0 [list set $k $v]}\nputs $clock_perod\n",
            "3:6",
            "clock_perod",
            "clock_period",
        ),
    ] {
        let finding =
            format!("{at} can't read \"{name}\": no such variable; did you mean \"{meant}\"?");
        check("unknown-variable", src, &[&finding]);
    }
}

/// What a tool, a file plume can't see or the file itself may set.
#[test]
fn misspelled_top_level_variables_abstain() {
    clean(
        "unknown-variable",
        &[
            // Named more than once: a tool's variable, or one set in a way
            // plume doesn't follow.
            "set clock_period 2\nputs $clock_perod\nputs $clock_perod\n",
            "set clock_period 2\n# clock_perod: set by the tool\nputs $clock_perod\n",
            "set clock_period 2\nset ::clock_perod 3\nputs $clock_perod\n",
            "set clock_period 2\nget_opts -into clock_perod\nputs $clock_perod\n",
            "set clock_period 2\nredirect {set clock_perod 1}\nputs $clock_perod\n",
            "set clock_period 2\nproc p {} {global clock_perod; set clock_perod 1}\nputs $clock_perod\n",
            // Guarded, caught, or another interpreter's.
            "set clock_period 2\nif {[info exists clock_perod]} {puts $clock_perod}\n",
            "set clock_period 2\nif {[info exists $x]} {puts $clock_perod}\n",
            "set clock_period 2\ncatch {puts $clock_perod}\n",
            "set clock_period 2\ninterp eval child {puts $clock_perod}\n",
            // Set only later, only in another scope, or not for sure by
            // that name.
            "puts $clock_perod\nset clock_period 2\n",
            "proc p {} {set clock_period 2; return $clock_period}\nputs $clock_perod\n",
            "namespace eval a {variable clock_period 2}\nputs $clock_perod\n",
            "my_tool {set clock_period 2}\nputs $clock_perod\n",
            "namespace eval a {variable clock_period; puts $clock_perod}\n",
            // An array and a scalar.
            "set clock_period 2\nputs $clock_perod(a)\n",
            "array set clock_period {a 1}\nputs $clock_perod\n",
            // Names that go together.
            "set corners {a b}\nputs $corner\n",
            "set corner a\nputs $corners\n",
            "set layer_10_width 2\nputs $layer_11_width\n",
            "set metal1_pitch 2\nputs $metal2_pitch\n",
            "set DESIGN top\nputs $design\n",
            "set vdda 1\nputs $vddd\n",
            "set max_ns 1\nputs $min_ns\n",
            "set core_llx 1\nputs $core_ulx\n",
            "set coreLlx 1\nputs $coreUlx\n",
            // Words of their own.
            "set max_slack 1\nputs $max_stack\n",
            "set cell_size 1\nputs $cell_site\n",
            "set spef_file a\nputs $spec_file\n",
            "set route_dir a\nputs $router_dir\n",
            "set tech_lef a\nputs $tech_def\n",
            "set setup_wns 1\nputs $setup_tns\n",
            "set clk_p a\nputs $clk_n\n",
            "set row_h 1\nputs $row_w\n",
            "set clk a\nputs $clkb\n",
            "set lib_dir a\nputs $libs_dir\n",
            // Two ways to join words.
            "set max_layer 1\nputs $maxlayer\n",
            // The command that reads the tool's variable names it anew.
            "set lib_file $libb_file\nputs $lib_file\n",
            "set lib_file [glob $libb_file/*]\n",
            "set clock_period [expr {$clock_perod * 2}]\n",
            "lassign $pairr pair rest\n",
            "foreach pairt $pairtt {puts $pairt}\n",
            "set cworst_lib a\nputs $ccworst_lib\n",
            // The part is in another name of the file: a word of the
            // project's.
            "set run_flavor a\nset flavr_dir b\nputs $run_flavr\n",
            // More than one part, or more than one slip.
            "set clock_period 2\nputs $clokc_perod\n",
            "set clock_period 2\nputs $clock_perd\n",
            "set clock__period 2\nputs $clock_period\n",
            // Set by a computed name that goes with it.
            "set clock_period 2\nforeach x $l {set clock_$x 1}\nputs $clock_perod\n",
            "set clock_period 2\nforeach x $l {set ${x}_perod 1}\nputs $clock_perod\n",
            "set clock_period 2\ndict with cfg {puts $clock_perod}\n",
            // Tcl's own, one letter from the file's.
            "set tcl_versoin 1\nputs $tcl_version\n",
        ],
    );
}

/// Every condition again with the settings' globals.
#[test]
fn a_misspelled_known_global_is_known() {
    let src = "set clock_period 2\nputs $clock_perod\n";
    for (known, count) in [("clock_perod", 0), ("::clock_perod", 0), ("other", 1)] {
        let options = LintOptions {
            known_globals: vec![known.to_owned()],
            ..LintOptions::default()
        };
        let found = common::rule_findings_with(src, "unknown-variable", options);
        assert_eq!(found.len(), count, "{known}: {found:?}");
    }
}

#[test]
fn unused_variables() {
    const R: &str = "unused-variable";
    check(
        R,
        "proc p {} {\n    set x 1\n    return\n}\n",
        &["2:9 variable \"x\" is set but never read"],
    );
    check(
        R,
        "proc p {} {set x 1; set x 2; return}\n",
        &["1:16 variable \"x\" is set but never read"],
    );
    check(
        R,
        "proc p {} {incr n; return}\n",
        &["1:17 variable \"n\" is set but never read"],
    );
    check(
        R,
        "proc p {} {set d [dict create]; dict set d k v; return}\n",
        &["1:16 variable \"d\" is set but never read"],
    );
}

#[test]
fn unused_variables_abstain() {
    clean(
        "unused-variable",
        &[
            "proc p {} {set x 1; return $x}\n",
            "proc p {} {set _x 1; return}\n",
            "proc p {} {set z 1; apply {{} {upvar 1 z q; puts $q}}}\n",
            "proc p {} {regexp {(a)} $s -> m}\n",
            "proc p {} {foreach {a b} $l {puts $a}}\n",
            "proc p {} {set x 1; my_cmd x}\n",
            "proc p {} {set x 1; subst {$x}}\n",
            "proc p {} {global g; set g 1; return}\n",
            "set x 1\n",
            "proc p {} {array set a {x 1}; parray a}\n",
            "proc p {} {set x 1; eval $cmd}\n",
            "proc p {} {set t {$x}; set x 1; return [subst $t]}\n",
        ],
    );
}

/// `tdbc` and `sqlite3` read the variables that their SQL names.
#[test]
fn variables_that_sql_reads_are_used() {
    const R: &str = "unused-variable";
    clean(
        R,
        &[
            "proc p {} {set x 1; db eval {INSERT INTO t VALUES(:x)}; return}\n",
            "proc p {} {set x 1; db eval {SELECT a FROM t WHERE b=@x}; return}\n",
            "proc p {} {set x 1; db eval \"SELECT a FROM $t WHERE b = :x\"; return}\n",
            "proc p {} {set x 1; $db allrows {SELECT a, :x\nFROM t}; return}\n",
            "proc p {} {set sql {DELETE FROM t WHERE b > :x}; set x 1; db eval $sql; return}\n",
            "proc p {} {set x 1; db eval \"SELECT a FROM t WHERE b=\\n:x\"; return}\n",
            // SQL of another body, or of the file, that this one may run.
            "set sql {VALUES(:x)}\nproc p {} {set x 1; db eval $::sql; return}\n",
            "oo::class create C {\n variable s\n constructor {db} {set s [$db prepare {VALUES(:x)}]}\n \
             method m {} {set x 1; $s execute; return}\n}\n",
        ],
    );
    // SQL of another body when this one calls nothing that may run it, a longer
    // name, and what is no binding.
    for other in [
        "return}; proc q {} {db eval {VALUES(:x)}",
        "db eval {VALUES(:xy, :y)}",
        "puts a::x",
        "puts $::h:x",
        "puts a@x",
        "puts [h]:x",
    ] {
        check(
            R,
            &format!("proc p {{}} {{set x 1; {other}; return}}\n"),
            &["1:16 variable \"x\" is set but never read"],
        );
    }
}

#[test]
fn unused_parameters() {
    const R: &str = "unused-parameter";
    check(
        R,
        "proc p {a b} {return $a}\n",
        &["1:11 parameter \"b\" is never used"],
    );
    check(
        R,
        "oo::class create C {method m {x} {}}\n",
        &["1:31 parameter \"x\" is never used"],
    );
}

#[test]
fn unused_parameters_abstain() {
    clean(
        "unused-parameter",
        &[
            "proc p {args} {}\n",
            "proc p {_a} {}\n",
            "proc p {a} {my_cmd a}\n",
            "proc p {a} {eval $c}\n",
        ],
    );
}

#[test]
fn unused_parameter_is_off_by_default() {
    assert_eq!(
        common::findings("proc p {a b} {return $a}\n"),
        [] as [&str; 0]
    );
}

#[test]
fn array_scalar_mismatches() {
    const R: &str = "array-scalar-mismatch";
    check(
        R,
        "proc p {} {set a(1) x; return $a}\n",
        &["1:31 variable \"a\" is used as both an array and a scalar"],
    );
    check(
        R,
        "set a 1\nputs $a(x)\n",
        &["2:6 variable \"a\" is used as both an array and a scalar"],
    );
}

#[test]
fn array_scalar_mismatches_abstain() {
    clean(
        "array-scalar-mismatch",
        &[
            "proc p {} {set a(1) x; unset a; set a 2; return $a}\n",
            "proc p {} {array set a {}; set a(x) 1; return [array get a]}\n",
            "proc p {} {set a 1; info exists a(x)}\n",
        ],
    );
}

#[test]
fn array_scalar_mismatches_across_branches() {
    const R: &str = "array-scalar-mismatch";
    // tcltest's `Usage`: `type($opt)` in one branch, `set type` in the other.
    clean(
        R,
        &[
            "proc p {c l} {if {$c} {lassign $l x a(1)} else {set a 2; return $a}}\n",
            "proc p {k} {switch $k {x {set a(1) 1} y {return $a}}}\n",
        ],
    );
    check(
        R,
        "proc p {c} {if {$c} {set a(1) 1}; return $a}\n",
        &["1:42 variable \"a\" is used as both an array and a scalar"],
    );
    // A conflict inside one branch still counts.
    check(
        R,
        "proc p {c} {if {$c} {set a(1) 1} else {set a 2; return $a(1)}}\n",
        &["1:56 variable \"a\" is used as both an array and a scalar"],
    );
}

#[test]
fn corpus_reductions_abstain() {
    // safe.tcl: opt's parser sets the variables of a registered
    // description, and a helper reads `Args` through `upvar`.
    clean(
        "unknown-variable",
        &["proc p {args} {set Args [::tcl::OptKeyParse k $args]; return $slave}\n"],
    );
    clean(
        "unused-variable",
        &[
            "proc q {} {foreach v {Args} {upvar $v $v}; return $Args}\nproc p {args} {set Args [::tcl::OptKeyParse k $args]; q}\n",
            "proc p {args} {set Args [::tcl::OptKeyParse k $args]; tcl::OptProcArgGiven -x}\n",
            // http-2.9.8.tm: `variable $token` may link any name.
            "proc p {token} {variable $token; set tk [namespace tail $token]}\n",
            // tcltest: the tail of a substituted namespace is linked.
            "proc p {} {variable [namespace parent]::outData; append outData x}\n",
            // clock.tcl: `[incr fieldCount]` uses the counter.
            "proc p {} {set n 0; dict set f k [incr n]; return $f}\n",
        ],
    );
    clean(
        "unknown-variable",
        &["proc q {} {uplevel 1 {set x 1}}\nproc p {} {q; return $x}\n"],
    );
}

#[test]
fn quoted_and_braced_names_abstain() {
    // A quoted word without substitutions or a braced word may name a
    // variable for a command that sets it, as a bare word may.
    clean(
        "unknown-variable",
        &[
            "proc p {} {setit \"res\"; return $res}\nproc setit {n} {upvar 1 $n v; set v 1}\n",
            "proc p {} {setit {res}; return $res}\nproc setit {n} {upvar 1 $n v; set v 1}\n",
            "proc p {} {my_cmd \"res\"; return $res}\n",
            "proc p {} {my_cmd {res}; return $res}\n",
            "proc p {} {redirect -variable \"rpt\" {report_timing}; return $rpt}\n",
        ],
    );
    clean(
        "unused-variable",
        &[
            "proc p {} {set x 1; my_cmd \"x\"}\n",
            "proc p {} {set x 1; my_cmd {x}}\n",
            "proc p {} {set x 1; setit \"x\"}\n",
        ],
    );
    // A quoted word with a substitution names nothing plume can read.
    check(
        "unknown-variable",
        "proc p {} {my_cmd \"res$n\"; return $res}\n",
        &[
            "1:23 can't read \"n\": no such variable",
            "1:35 can't read \"res\": no such variable",
        ],
    );
}

#[test]
fn map_results_are_used() {
    clean(
        "unused-variable",
        &[
            "proc p {l} {set i 0; set idx [lmap x $l {incr i}]; return $idx}\n",
            "proc p {d} {set i 0; return [dict map {k v} $d {incr i}]}\n",
        ],
    );
    check(
        "unused-variable",
        "proc p {l} {foreach x $l {incr i}}\n",
        &["1:32 variable \"i\" is set but never read"],
    );
}

#[test]
fn array_scalar_mismatches_abstain_on_links() {
    // The linked variable's shape is decided outside the scope.
    clean(
        "array-scalar-mismatch",
        &[
            "proc cb {n1 n2 op} {upvar 1 $n1 v; if {$n2 ne \"\"} {return $v($n2)}; return $v}\n",
            "proc show {name} {upvar 1 $name v; if {[array exists v]} {puts $v(k); return}; puts $v}\n",
            "proc p {} {global g; set g(1) 1; return $g}\n",
        ],
    );
}

#[test]
fn array_unset_without_a_pattern_deletes() {
    const R: &str = "array-scalar-mismatch";
    clean(
        R,
        &["proc p {} {set a(1) x; array unset a; set a 2; return $a}\n"],
    );
    check(
        R,
        "proc p {} {set a(1) x; array unset a x*; set a 2; return $a}\n",
        &["1:46 variable \"a\" is used as both an array and a scalar"],
    );
}

#[test]
fn missing_dollars() {
    const R: &str = "missing-dollar";
    let src = "proc p {l} {return [llength l]}\n";
    check(R, src, &["1:29 \"l\" is a variable; did you mean \"$l\"?"]);
    assert_eq!(
        common::fixed(src, R),
        ["proc p {l} {return [llength $l]}\n"]
    );
    check(
        R,
        "proc p {} {set n 1; set i 0; incr i n}\n",
        &["1:37 \"n\" is a variable; did you mean \"$n\"?"],
    );
    check(
        R,
        "proc p {d} {dict get d key}\n",
        &["1:22 \"d\" is a variable; did you mean \"$d\"?"],
    );
    check(
        R,
        "proc p {s} {string length s}\n",
        &["1:27 \"s\" is a variable; did you mean \"$s\"?"],
    );
}

#[test]
fn missing_dollars_at_each_position() {
    const R: &str = "missing-dollar";
    // Each source's finding is at the word after the marker.
    for (src, marker) in [
        ("proc p {l} {lsort -integer l}\n", "-integer "),
        ("proc p {l} {lsearch -exact l x}\n", "-exact "),
        ("proc p {l} {join l ,}\n", "join "),
        ("proc p {l} {lindex l 0}\n", "lindex "),
        ("proc p {d} {dict exists d k}\n", "exists "),
        ("proc p {} {global l; llength l}\n", "llength "),
    ] {
        let col = src.find(marker).unwrap() + marker.len() + 1;
        let name = &src[col - 1..col];
        check(
            R,
            src,
            &[&format!(
                "1:{col} \"{name}\" is a variable; did you mean \"${name}\"?"
            )],
        );
    }
    // Not a value position: `lsort`'s option value, `lsearch`'s pattern,
    // `incr`'s variable, a quoted or braced word.
    clean(
        R,
        &[
            "proc p {cmp l} {lsort -command cmp $l}\n",
            "proc p {l x} {lsearch $l x}\n",
            "proc p {i} {incr i}\n",
            "proc p {l} {llength \"l\"}\n",
            "proc p {l} {llength {l}}\n",
        ],
    );
}

#[test]
fn missing_dollars_abstain() {
    clean(
        "missing-dollar",
        &[
            "proc p {} {llength l}\n",
            "proc p {l} {lappend l x}\n",
            "set l {}\nllength l\n",
            "proc p {name} {dict get $d name}\n",
            "proc p {l} {llength $l}\n",
            "proc p {} {llength l; set l 1}\n",
        ],
    );
}

#[test]
fn dollars_in_names() {
    const R: &str = "dollar-in-name";
    check(
        R,
        "proc p {x} {set $x 1}\n",
        &["1:17 \"$x\" uses the value of x as a variable name; did you mean \"x\"?"],
    );
    check(
        R,
        "proc p {i} {incr $i}\n",
        &["1:18 \"$i\" uses the value of i as a variable name; did you mean \"i\"?"],
    );
    check(
        R,
        "proc p {l} {lappend $l a}\n",
        &["1:21 \"$l\" uses the value of l as a variable name; did you mean \"l\"?"],
    );
    check(
        R,
        "upvar 1 a $b\n",
        &["1:11 \"$b\" uses the value of b as a variable name; did you mean \"b\"?"],
    );
}

#[test]
fn dollars_in_names_abstain() {
    clean(
        "dollar-in-name",
        &[
            "proc p {name} {upvar 1 $name v}\n",
            "proc p {varName} {set $varName 1}\n",
            "proc p {} {global $g}\n",
            "proc p {v} {info exists $v}\n",
            "proc p {v} {unset $v}\n",
            "set x $y\n",
            "proc p {v} {set ${v}_list 1}\n",
        ],
    );
}

#[test]
fn dollars_in_names_corpus_reductions_abstain() {
    clean(
        "dollar-in-name",
        &[
            // safe.tcl: `upvar $v $v` links the caller's variable of the
            // same name.
            "proc p {} {foreach v {Args statics} {upvar $v $v}; return $Args}\n",
            "proc p {n} {upvar 1 $n $n}\n",
            // tcltest: `[set $index]` reads the variable `index` names.
            "proc p {} {foreach index {a b} {lappend out [set $index]}; return $out}\n",
            "proc p {a} {parray $a}\n",
        ],
    );
    // A different name on the other side is still a finding.
    check(
        "dollar-in-name",
        "proc p {v} {upvar 1 v $v}\n",
        &["1:23 \"$v\" uses the value of v as a variable name; did you mean \"v\"?"],
    );
}

#[test]
fn possibly_unset_variables() {
    const R: &str = "possibly-unset-variable";
    check(
        R,
        "proc p {c} {\n    if {$c} {set x 1}\n    return $x\n}\n",
        &["3:12 \"x\" may be unset here"],
    );
    check(
        R,
        "proc p {} {\n    puts $x\n    set x 1\n}\n",
        &["2:10 \"x\" may be unset here"],
    );
    check(
        R,
        "proc p {s} {regexp {(a)} $s -> m; return $m}\n",
        &["1:42 \"m\" may be unset here"],
    );
}

#[test]
fn possibly_unset_variables_abstain() {
    clean(
        "possibly-unset-variable",
        &[
            "proc p {c} {if {$c} {set x 1} else {set x 2}; return $x}\n",
            "proc p {} {set x 1; if {1} {puts $x}}\n",
            "proc p {l} {foreach i $l {puts $i}}\n",
            "proc p {} {catch {foo} r; return $r}\n",
            "proc p {} {global g; return $g}\n",
            "proc p {} {if {[info exists x]} {return $x}; set x 1}\n",
            "proc p {s} {switch $s {a {set x 1} default {set x 2}}; return $x}\n",
        ],
    );
}

#[test]
fn possibly_unset_variables_corpus_reductions_abstain() {
    clean(
        "possibly-unset-variable",
        &[
            // auto.tcl, safe.tcl, tcltest: a write in a command substitution
            // that runs before the read.
            "proc p {f} {while {[gets $f line] >= 0} {puts $line}}\n",
            "proc p {} {if {[catch {foo} msg]} {return $msg}}\n",
            "proc p {} {if {![catch {foo} s]} {puts $s}}\n",
            "proc p {} {set e [catch {foo} msg opts]; if {$e} {return -options $opts $msg}}\n",
            "proc p {} {if {[set r [foo]] ne {}} {return $r} elseif {[set r [bar]] ne {}} {return $r}}\n",
            "proc p {} {if {[catch {eof stdin} r] || $r} {return}}\n",
            "proc p {e} {append res [read [set chan [open $e r]]][close $chan]; return $res}\n",
            // clock.tcl, history.tcl, http: `for`'s start script.
            "proc p {n} {for {set i 0} {$i < $n} {incr i} {puts $i}}\n",
            // auto.tcl: a match in a condition sets what its body reads.
            "proc p {s} {if {[regexp {(a)} $s -> m]} {return $m}}\n",
            "proc p {f} {while {[gets $f l] >= 0 && [regexp {(a)} $l -> m]} {puts $m}}\n",
            // platform, tm.tcl: `foreach ... break` assigns a list.
            "proc p {v} {foreach {major minor} [split $v .] break; return $major$minor}\n",
            // A loop over literal lists runs at least once.
            "proc p {} {foreach x {1 2} {}; return $x}\n",
            "proc p {} {foreach {a b} {1 2} c {3} {}; return $a$b$c}\n",
            // Branches that leave don't need to write.
            "proc p {c} {if {$c} {set x 1} else {error bad}; return $x}\n",
            "proc p {c} {if {$c} {set x 1} elseif {$c > 1} {set x 2} else return; return $x}\n",
            "proc p {s} {switch -- $s {a {set x 1} b - c {set x 2} default {return}}; return $x}\n",
            // safe.tcl: a `catch` or `try` whose failure leaves.
            "proc p {f} {if {[catch {set r [open $f]} msg]} {return -code error $msg}; return $r}\n",
            "proc p {} {try {set e [foo]} on error msg {return -code error $msg}; return $e}\n",
            "proc p {} {try {foo} finally {set d 1}; return $d}\n",
            // clock.tcl: a read in a `catch` is caught.
            "proc p {c} {if {$c} {set d 1}; catch {puts $d}}\n",
            "proc p {c} {if {$c} {set d 1}; try {puts $d} on error {} {}}\n",
            // msgcat: a later condition runs before the bodies after it.
            "proc p {a} {if {$a} {} elseif {1 == [catch {foo} err derr]} {puts [list $err $derr]}}\n",
            // http: as does its match.
            "proc p {c} {if {[regexp {a(b)} $c -> n]} {return $n} elseif {[regexp {c(d)} $c -> e]} {return $e}}\n",
            // msgcat: a failed match leaves.
            "proc p {v} {if {![regexp {^(a)(b)?$} $v -> l t]} {return -code error bad}; return $l$t}\n",
            // Branches that may all write, as an unknown command may.
            "proc p {c} {if {$c} {my_set x} else {my_set x}; return $x}\n",
            "proc p {c} {if {$c} {my_set x} else {set x 1}; return $x}\n",
            // safe.tcl: a failed match sets a default.
            "proc p {v} {if {![regexp {(a)} $v -> d]} {set d .}; return $d}\n",
        ],
    );
    check(
        "possibly-unset-variable",
        "proc p {} {try {puts $x} on ok r {}; set x 1}\n",
        &["1:22 \"x\" may be unset here"],
    );
    check(
        "possibly-unset-variable",
        "proc p {a} {if {$a} {return $e} elseif {[catch {foo} e]} {}}\n",
        &["1:29 \"e\" may be unset here"],
    );
    check(
        "possibly-unset-variable",
        "proc p {v} {if {![regexp {(a)} $v -> l]} {puts no}; return $l}\n",
        &["1:60 \"l\" may be unset here"],
    );
    // A substitution an operator may skip, a match outside the guarded
    // body, a handler that falls through: still may be unset.
    check(
        "possibly-unset-variable",
        "proc p {c} {if {$c || [catch {foo} r]} {return $r}}\n",
        &["1:48 \"r\" may be unset here"],
    );
    check(
        "possibly-unset-variable",
        "proc p {s} {if {[regexp {(a)} $s -> m]} {}; return $m}\n",
        &["1:52 \"m\" may be unset here"],
    );
    check(
        "possibly-unset-variable",
        "proc p {} {try {set e [foo]} on error msg {puts $msg}; return $e}\n",
        &["1:63 \"e\" may be unset here"],
    );
    check(
        "possibly-unset-variable",
        "proc p {n} {for {} {$n > 0} {set i $n} {puts $i}}\n",
        &["1:46 \"i\" may be unset here"],
    );
    check(
        "possibly-unset-variable",
        "proc p {l} {foreach {a b} $l {}; return $a}\n",
        &["1:41 \"a\" may be unset here"],
    );
    check(
        "possibly-unset-variable",
        "proc p {} {foreach x {} {}; return $x}\n",
        &["1:36 \"x\" may be unset here"],
    );
}

#[test]
fn possibly_unset_variables_after_unproven_matches() {
    // A match guards only the then-body (and later `&&` operands) of a
    // condition that is the `regexp` call or a top-level `&&` chain of it.
    let cases: &[(&str, &str)] = &[
        // `||` and `?` run the body when the match may have failed.
        (
            "proc p {s c} {if {[regexp {(a)} $s -> m] || $c} {return $m}}\n",
            "1:57 \"m\" may be unset here",
        ),
        (
            "proc p {s a b} {if {[regexp {(a)} $s -> m] && $a || $b} {return $m}}\n",
            "1:65 \"m\" may be unset here",
        ),
        (
            "proc p {s} {if {[regexp {(a)} $s -> m] ? 1 : 1} {return $m}}\n",
            "1:57 \"m\" may be unset here",
        ),
        (
            "proc p {s} {if {[regexp {(a)} $s -> m] || $m eq \"\"} {}}\n",
            "1:43 \"m\" may be unset here",
        ),
        // The else and elseif branches run when it failed.
        (
            "proc p {s} {if {[regexp {(a)} $s -> m]} {} else {return $m}}\n",
            "1:57 \"m\" may be unset here",
        ),
        (
            "proc p {s c} {if {[regexp {(a)} $s -> m]} {} elseif {$c} {return $m}}\n",
            "1:66 \"m\" may be unset here",
        ),
        (
            "proc p {s} {if {[regexp {(a)} $s -> m]} {} elseif {$m eq \"a\"} {}}\n",
            "1:52 \"m\" may be unset here",
        ),
        // A comparison or a negation is true when it failed.
        (
            "proc p {s} {if {[regexp {(a)} $s -> m] == 0} {return $m}}\n",
            "1:54 \"m\" may be unset here",
        ),
        (
            "proc p {s} {if {![regexp {(a)} $s -> m]} {return $m}}\n",
            "1:50 \"m\" may be unset here",
        ),
        (
            "proc p {s} {while {![regexp {(a)} $s -> m]} {return $m}}\n",
            "1:53 \"m\" may be unset here",
        ),
        (
            "proc p {s} {if {![regexp {(a)} $s -> m]} {puts $m} else {puts yes}}\n",
            "1:48 \"m\" may be unset here",
        ),
        // The `else` of a negation with more around it runs when it failed.
        (
            "proc p {s c} {if {![regexp {(a)} $s -> m] && $c} {puts no} else {puts $m}}\n",
            "1:71 \"m\" may be unset here",
        ),
        // The match isn't the substitution's value.
        (
            "proc p {s} {if {[string length [regexp {(a)} $s -> m]]} {return $m}}\n",
            "1:65 \"m\" may be unset here",
        ),
        (
            "proc p {s} {if {[regexp {(a)} $s -> m; expr 1]} {return $m}}\n",
            "1:57 \"m\" may be unset here",
        ),
        // A partial `scan` or `binary scan` sets only some variables, and
        // its count is true anyway.
        (
            "proc p {s} {if {[scan $s \"%d %d\" a b]} {return $b}}\n",
            "1:48 \"b\" may be unset here",
        ),
        (
            "proc p {s} {if {[binary scan $s cc a b]} {return $b}}\n",
            "1:50 \"b\" may be unset here",
        ),
        (
            "proc p {s} {if {![scan $s \"%d %d\" a b]} {return}; return $b}\n",
            "1:58 \"b\" may be unset here",
        ),
        (
            "proc p {s} {if {![binary scan $s cc a b]} {return}; return $b}\n",
            "1:60 \"b\" may be unset here",
        ),
    ];
    let found: Vec<(&str, Vec<String>)> = cases
        .iter()
        .map(|(src, _)| (*src, rule_findings(src, "possibly-unset-variable")))
        .collect();
    let expected: Vec<(&str, Vec<String>)> = cases
        .iter()
        .map(|(src, f)| (*src, vec![f.to_string()]))
        .collect();
    assert_eq!(found, expected);
    // What a match does guard.
    clean(
        "possibly-unset-variable",
        &[
            "proc p {s} {if {[regexp {(a)} $s -> m] && $m eq \"a\"} {return $m}}\n",
            "proc p {s c} {if {$c && [regexp {(a)} $s -> m]} {return $m}}\n",
            "proc p {s c} {if {([regexp {(a)} $s -> m] && $c)} {return $m}}\n",
            "proc p {s} {if {[regexp {(a)} $s -> m]} then {return $m}}\n",
            "proc p {s} {if {[regexp {(a)} $s -> m]} {return $m} else {return}}\n",
            "proc p {s} {while {[regexp {(a)} $s -> m]} {set s [string range $s 1 end]; puts $m}}\n",
            // The `else` body of a negated match runs when it succeeded.
            "proc p {s} {if {![regexp {(a)} $s -> m]} {puts no} else {puts $m}}\n",
            "proc p {s} {if {![regexp {(a)} $s -> m]} {puts no} {puts $m}}\n",
        ],
    );
}

#[test]
fn possibly_unset_variables_switch_match_variables() {
    // `switch -matchvar`/`-indexvar` set their variables before any body
    // runs, to an empty list for `default` (tclsh 8.6).
    clean(
        "possibly-unset-variable",
        &[
            "proc p {s} {switch -regexp -matchvar m -- $s {{^a(b)} {return $m} default {puts $m}}}\n",
            "proc p {s} {switch -regexp -indexvar i -- $s {{^a} {return $i}}}\n",
            "proc p {s} {switch -regexp -matchvar m -- $s {^a} {return $m} default {puts $m}}\n",
            "proc p {s} {switch -regexp -matchvar m -- $s {{^a} - {^b} {return $m}}}\n",
        ],
    );
    // Another variable read in a body still may be unset.
    check(
        "possibly-unset-variable",
        "proc p {s} {switch -regexp -- $s {{^a} {return $m}}; set m 1}\n",
        &["1:48 \"m\" may be unset here"],
    );
}

#[test]
fn possibly_unset_variable_is_off_by_default() {
    assert_eq!(
        common::findings("proc p {} {\n    puts $x\n    set x 1\n}\n"),
        [] as [&str; 0]
    );
}

/// Arms of `if` that Tcl never runs because of a literal condition: no
/// finding, and nothing in them is a fact. Checked with tclsh 8.6.17.
#[test]
fn never_run_if_arms_give_no_variable_findings() {
    const R: &str = "unknown-variable";
    for condition in [
        "0", "{0}", "{ 0 }", "00", "0.0", "0x0", "false", "FALSE", "f", "no", "n", "off", "of",
        "\"0\"", "-0", "+0", "-0.0", "{ -0x0 }",
    ] {
        clean(
            R,
            &[&format!("proc p {{}} {{if {condition} {{puts $x}}}}\n")],
        );
    }
    clean(
        R,
        &[
            "proc p {} {if 0 then {puts $x}}\n",
            "proc p {c} {if $c {} elseif 0 {puts $x}}\n",
            "proc p {} {if 1 {} else {puts $x}}\n",
            "proc p {} {if -1 {} else {puts $x}}\n",
            "proc p {} {if yes {} elseif {$y} {puts $x} else {puts $z}}\n",
            "proc p {} {if true {} {puts $x}}\n",
            "if 0 {puts $nosuch}\n",
            "proc p {} {mytool {if 0 {set x 1}}}\n",
        ],
    );
    // A computed condition is not folded, and `o` and `08` are errors.
    for condition in [
        "{1 == 2}", "{!1}", "$c", "o", "08", "1", "+1", "-1", "{- 0}", "-f",
    ] {
        check(
            R,
            &format!("proc p {{c}} {{if {condition} {{puts $x}}}}\n"),
            &[&format!(
                "1:{} can't read \"x\": no such variable",
                23 + condition.len()
            )],
        );
    }
    // The words of a never-run arm are still substituted.
    check(
        R,
        "proc p {} {if 0 \"puts $x\"}\n",
        &["1:23 can't read \"x\": no such variable"],
    );
    // The arm sets nothing.
    check(
        R,
        "proc p {} {if 0 {set x 1}; puts $x}\n",
        &["1:33 can't read \"x\": no such variable"],
    );
    check(
        "unused-variable",
        "proc p {} {set x 1; if 0 {puts $x}}\n",
        &["1:16 variable \"x\" is set but never read"],
    );
    clean(
        "possibly-unset-variable",
        &[
            "proc p {} {if 0 {} else {set x 1}; return $x}\n",
            "proc p {} {if 1 {set x 1} else {}; return $x}\n",
        ],
    );
}

/// A command plume can't name may be a proc of the file that reads a
/// variable of its caller with `upvar` (tcllib's `dns/spf.tcl` and
/// `fumagic/rtcore.tcl`).
#[test]
fn unused_variables_a_computed_call_may_read_by_upvar() {
    const R: &str = "unused-variable";
    const READER: &str = "proc _include {} {upvar seen_domains Seen; return $Seen}\n";
    clean(
        R,
        &[
            &format!("{READER}proc Spf {{m}} {{set seen_domains d; ::spf::_$m}}\n"),
            &format!("{READER}proc Spf {{m}} {{set seen_domains d; return [$m]}}\n"),
            "proc > {} {upvar #1 level level; incr level}\nproc coro {tests} {set level 0; {*}$tests}\n",
            "proc g {} {upvar 1 a(k) v; puts $v}\nproc f {cmd} {set a(k) 1; $cmd}\n",
        ],
    );
    // No computed call, another name, or `upvar #0`, which reads a global.
    for (src, at) in [
        (
            format!("{READER}proc Spf {{}} {{set seen_domains d; return}}\n"),
            "2:18",
        ),
        (
            "proc g {} {upvar #0 seen_domains s; puts $s}\nproc Spf {m} {set seen_domains d; $m}\n"
                .to_owned(),
            "2:19",
        ),
    ] {
        check(
            R,
            &src,
            &[&format!(
                "{at} variable \"seen_domains\" is set but never read"
            )],
        );
    }
}

/// A file with a proc named `variable`, `global` or `upvar` in some
/// namespace still has the built-in one everywhere that proc isn't (tcllib's
/// `tool/tool.tcl`).
#[test]
fn linking_commands_beside_a_proc_of_their_name() {
    const R: &str = "unused-variable";
    clean(
        R,
        &[
            "namespace eval t::define {proc variable {n} {}}\nproc t::make {k} {foreach n {a b} {variable $n}; set info($k) 1}\n",
            "proc define::global {n} {}\nproc make {n} {global $n; set y 1; return}\n",
            "proc define::upvar {a b} {}\nproc make {n} {upvar #0 $n y; set y 1; return}\n",
        ],
    );
    // In that namespace the proc is what runs, and links nothing.
    check(
        R,
        "namespace eval t {proc variable {n} {}\n proc make {} {variable x; set y 1; return}}\n",
        &["2:32 variable \"y\" is set but never read"],
    );
}

/// Every `strict` finding of `src` as `(rule, line, message)`: no column,
/// since a longer level word moves the words after it.
fn strict_findings(src: &str) -> Vec<(&'static str, String, String)> {
    let rules = RuleSet::for_mode(Mode::Strict, &[] as &[&str], &[] as &[&str]).unwrap();
    diagnostics(src, &options_with(rules))
        .into_iter()
        .map(|d| {
            let at = position(src, d.range.start());
            let line = at.split(':').next().unwrap_or_default().to_owned();
            (d.rule, line, d.message)
        })
        .collect()
}

/// tclsh 8.6.17 reads `0x1`, `+1`, `01`, `{ 1}`, `0b1` and `0o1` as level
/// 1, and `#00`, `#0x0` and `#+0` as `#0`, so each program gives the
/// findings its `1` or `#0` form gives. `{L}` is the level word.
#[test]
fn level_spellings_read_as_their_value() {
    let relative: &[&str] = &[
        "proc setx {} {uplevel {L} {set x 1}}\nproc f {} {setx; return $x}\n",
        "proc g {n} {upvar {L} $n v; set v 1}\nproc f {} {g y; return $y}\nproc h {n} {g $n; return $x}\n",
        "proc p {} {upvar {L} y z; return $z}\n",
        "proc p {s} {uplevel {L} $s}\n",
        "proc p {a} {uplevel {L} set x $a}\n",
        "proc p {a b} {uplevel {L} $a $b}\n",
        "proc p {} {set u 1; uplevel {L} {puts $u}}\n",
    ];
    let global: &[&str] = &[
        "proc setx {} {uplevel {L} {set x 1}}\nproc f {} {setx; return $x}\n",
        "proc p {} {upvar {L} cfg c; return $c}\n",
        "proc p {n} {upvar {L} $n c; return $c}\n",
        "proc p {a} {uplevel {L} set x $a}\n",
        "set y 1\nproc p {} {uplevel {L} {puts $y; set z 1}}\n",
        "proc g {} {upvar {L} seen s; puts $s}\nproc f {m} {set seen d; $m}\n",
    ];
    for (programs, base, spellings) in [
        (
            relative,
            "1",
            ["0x1", "+1", "01", "{ 1}", "0b1", "0o1"].as_slice(),
        ),
        (global, "#0", ["#00", "#0x0", "#+0"].as_slice()),
    ] {
        for program in programs {
            let expected = strict_findings(&program.replace("{L}", base));
            for spelling in spellings {
                let src = program.replace("{L}", spelling);
                assert_eq!(strict_findings(&src), expected, "src: {src:?}");
            }
        }
    }
}

/// A command plume can't see into may run its braced body here, so a proc
/// that reaches, called there, may set the variables of the proc that holds
/// it. tclsh 8.6.17 runs each negative row, with `fic` defined as `proc fic
/// {v coll body} {upvar 1 $v x; foreach x $coll {uplevel 1 $body}}`, and
/// fails the controls with `can't read`.
#[test]
fn possible_scripts_reach_in_proc_bodies() {
    const R: &str = "unknown-variable";
    const SET_DEFAULT: &str =
        "proc set_default {var val} {upvar 1 $var v; if {![info exists v]} {set v $val}}\n";
    const SET_X: &str = "proc set_x {} {uplevel 1 {set x 1}}\n";
    for src in [
        // A reaching proc of the file, called with a computed name.
        format!("{SET_DEFAULT}proc f {{l}} {{fic p $l {{set_default [lindex $p 0] 1}}; puts $x}}\n"),
        format!("{SET_X}proc f {{l}} {{fic p $l {{set_x}}; puts $x}}\n"),
        // Nested in a bundled command and a second unknown one.
        format!("{SET_X}proc f {{l}} {{fic p $l {{if {{1}} {{fic q {{1}} {{set_x}}}}}}; return $x}}\n"),
        // In a lambda body.
        format!("{SET_X}apply {{{{l}} {{fic p $l {{set_x}}; return $x}}}} {{1}}\n"),
        // An `uplevel` or `upvar` there is the holder's own reach.
        "proc g {l} {fic p $l {uplevel 1 {set x 1}}}\nproc f {l} {g $l; return $x}\n".to_owned(),
        "proc g {l n} {fic p $l {upvar 1 $n v; set v 1}}\nproc f {l n} {g $l $n; return $x}\n"
            .to_owned(),
        // A reaching callee passes its reach on to the holder.
        "proc setx {} {uplevel 2 {set x 1}}\nproc mid {l} {fic p $l {setx}}\nproc f {} {mid {1}; return $x}\n"
            .to_owned(),
    ] {
        check(R, &src, &[]);
    }
    for (src, expected) in [
        // The callee doesn't reach.
        (
            "proc note {var} {puts $var}\nproc f {l} {fic p $l {note [lindex $p 0]}; puts $x}\n",
            "2:49 can't read \"x\": no such variable",
        ),
        // The callee reaches only by names the call shows.
        (
            "proc def {var} {upvar 1 $var v; set v 1}\nproc f {l} {fic p $l {def a}; puts $x}\n",
            "2:36 can't read \"x\": no such variable",
        ),
        // The holder's callee reaches the holder only.
        (
            "proc set_x {} {uplevel 1 {set x 1}}\nproc mid {l} {fic p $l {set_x}}\nproc f {} {mid {1}; return $x}\n",
            "3:28 can't read \"x\": no such variable",
        ),
    ] {
        check(R, src, &[expected]);
    }
}

/// `tailcall` in a file checked on its own. tclsh 8.6 runs each
/// negative row and fails the controls with `can't read "x"`.
#[test]
fn tailcall_reach_outside_a_workspace() {
    const R: &str = "unknown-variable";
    for wrapper in [
        "proc sx {} {uplevel 1 {set x 1}}\nproc w {} {tailcall sx}\n",
        "proc w {} {tailcall set x 1}\n",
        "proc w {} {tailcall foreach x {1} {}}\n",
        "proc w {} {tailcall eval {set x 1}}\n",
        "proc sxx {} {uplevel 2 {set x 1}}\nproc v {} {tailcall sxx}\nproc w {} {v}\n",
        "proc v {} {tailcall uplevel 1 {set x 1}}\nproc w {} {v}\n",
        "proc w {} {set s {uplevel 1 {set x 1}}; eval $s}\n",
    ] {
        check(R, &format!("{wrapper}proc a {{}} {{w; puts $x}}\na\n"), &[]);
    }
    for wrapper in [
        "proc w {} {tailcall string length abc}\n",
        "proc w {} {tailcall uplevel #0 {set x 1}}\n",
        "proc w {} {tailcall tool_cmd}\n",
    ] {
        let src = format!("{wrapper}proc a {{}} {{w; puts $x}}\na\n");
        assert_eq!(rule_findings(&src, R).len(), 1, "src: {src:?}");
    }
}

/// Class variables that code plume can't read may declare.
/// tclsh 8.6 runs each negative row.
#[test]
fn class_variables_after_unread_code_outside_a_workspace() {
    const CLASS: &str =
        "oo::class create R {constructor {} {set x 1; return}; method g {} {return $x}}\n";
    for rule in ["unknown-variable", "unused-variable"] {
        for unread in [
            "set s {oo::define R variable x}\neval $s\n",
            "source v.tcl\n",
            "package require v\n",
            "set cmd oo::define\n$cmd R variable x\n",
        ] {
            check(rule, &format!("{CLASS}{unread}"), &[]);
        }
        for read in ["", "package require http\n", "set o [R new]\n$o g\n"] {
            let src = format!("{CLASS}{read}");
            assert_eq!(rule_findings(&src, rule).len(), 1, "src: {src:?}");
        }
    }
}

/// A method that reaches its caller, in a file checked on its own. tclsh 8.6
/// runs each negative row and fails the control.
#[test]
fn method_reach_outside_a_workspace() {
    const R: &str = "unknown-variable";
    const CLASS: &str = "oo::class create C {method m {} {uplevel 1 {set x 1}}}\nC create obj\n";
    for a in [
        "proc a {} {obj m; puts $x}\na\n",
        "proc a {} {set o [C new]; $o m; puts $x}\na\n",
        "proc a {o} {$o m; puts $x}\na obj\n",
        "proc a {l} {fic p $l {obj m}; puts $x}\n",
    ] {
        check(R, &format!("{CLASS}{a}"), &[]);
    }
    for src in [
        format!("{CLASS}proc a {{}} {{llength {{}}; puts $x}}\na\n"),
        "oo::class create C {method m {} {}}\nC create obj\nproc a {} {obj m; puts $x}\na\n"
            .to_owned(),
    ] {
        assert_eq!(rule_findings(&src, R).len(), 1, "src: {src:?}");
    }
}

/// A `set` that ends a body gives the body's result.
#[test]
fn a_last_write_is_the_result() {
    const R: &str = "unused-variable";
    clean(
        R,
        &[
            "proc p {l} {set mean [llength $l]}\n",
            "proc p {l} {set mean [llength $l]\n    # done\n}\n",
            "apply {{l} {set mean [llength $l]}} {}\n",
            // So does the last of several writes (Tcl's own `oo.test`).
            "proc p {l} {set s a; append s $l}\n",
            "proc p {l} {lappend out a; lappend out $l}\n",
            "proc p {l} {set n 1; incr n}\n",
            "oo::class create C {method m {l} {set mean [llength $l]}}\n",
            "proc p {} {dict set d a 1}\n",
            "proc p {} {set d {}; dict lappend d a 1}\n",
            "proc p {} {set l {1 2}; lset l 0 9}\n",
        ],
    );
    for src in [
        "proc p {} {dict set d a 1; return}\n",
        // `array set` returns nothing.
        "proc p {} {array set a {x 1}}\n",
        "proc p {l} {set mean [llength $l]; return}\n",
        "proc p {l} {foreach e $l {set last $e}}\n",
        "proc p {l} {foreach e $l {lappend out $e}}\n",
    ] {
        assert_eq!(rule_findings(src, R).len(), 1, "src: {src:?}");
    }
}

/// A branch that ends a body gives the body's result. tclsh 8.6 prints the
/// value for each quiet row.
#[test]
fn the_last_write_of_a_branch_is_the_result() {
    const R: &str = "unused-variable";
    clean(
        R,
        &[
            "proc p {c} {if {$c} {set r yes} else {set r no}}\n",
            "proc p {c} {if {$c} then {set r yes} elseif {$c > 2} {set r maybe}}\n",
            "proc p {x} {switch $x {a - b {set r yes} default {set r no}}}\n",
            "proc p {x} {switch -exact -- $x a {set r yes} default {set r no}}\n",
            "proc p {x c} {switch $x {a {if {$c} {set r 1} else {dict set r a 1}} b {incr r}}}\n",
            "proc p {} {try {error x} on error {} {set r no}}\n",
            "oo::class create C {method m {c} {if {$c} {set r yes} else {set r no}}}\n",
        ],
    );
    for src in [
        "proc p {c} {if {$c} {set r yes} else {set r no}; return}\n",
        // Not the last command of its branch.
        "proc p {c} {if {$c} {set r yes; puts a} else {puts b}}\n",
        "proc p {c} {if {$c} {while 1 {set r yes; break}} else {puts b}}\n",
        // `finally` gives no result.
        "proc p {} {try {puts a} finally {set r no}}\n",
        "proc p {c} {if {[set r $c] > 1 && $c} {puts a}; return}\nproc q {c} {catch {set r $c}}\n",
    ] {
        assert_eq!(rule_findings(src, R).len(), 1, "src: {src:?}");
    }
}

/// What a proc whose body is a word calls, in a file checked on its own.
/// tclsh 8.6 runs each quiet row and fails the controls.
#[test]
fn a_word_as_a_proc_body_is_its_commands() {
    const R: &str = "unknown-variable";
    for w in [
        "proc sx {} {uplevel 2 {set y 1}}\nproc w {} sx\n",
        "proc sx {n} {uplevel 2 [list set $n 1]}\nproc w {} \"sx y\"\n",
        "proc w {} \"uplevel 1 {set y 1}\"\n",
        "proc w {} uplevel\\ 1\\ {set\\ y\\ 1}\n",
        "proc sx {} {uplevel 1 {set y 1}}\nproc w {} {tailcall sx}\n",
        "proc sx {} {uplevel 1 {set y 1}}\nproc w {} \"tailcall sx\"\n",
    ] {
        check(R, &format!("{w}proc a {{}} {{w; return $y}}\na\n"), &[]);
    }
    for w in [
        // It sets `y` in `w`.
        "proc sx {} {uplevel 1 {set y 1}}\nproc w {} sx\n",
        "proc sx {} {uplevel 2 {set y 1}}\nproc w {} return\n",
    ] {
        let src = format!("{w}proc a {{}} {{w; return $y}}\na\n");
        assert_eq!(rule_findings(&src, R).len(), 1, "src: {src:?}");
    }
}

/// What the procs that a method calls reach, in a file checked on its own.
/// tclsh 8.6 runs each quiet row and fails the control.
#[test]
fn reach_through_methods_outside_a_workspace() {
    const R: &str = "unknown-variable";
    let src = |levels: u8, call: &str| {
        format!(
            "proc two {{}} {{uplevel {levels} {{set x 1}}}}\noo::class create C {{method m {{}} {{two}}}}\nproc a {{o}} {{{call}; puts $x}}\na [C new]\n"
        )
    };
    check(R, &src(2, "$o m"), &[]);
    assert_eq!(rule_findings(&src(1, "$o m"), R).len(), 1);
    let define =
        |line: &str| format!("oo::class create R {{method g {{}} {{return $x}}}}\n{line}\n");
    for line in [
        "mystery {oo::define $c variable x}",
        "interp alias {} def {} ::oo::define",
        "rename oo::define def",
        "namespace import oo::define",
    ] {
        check(R, &define(line), &[]);
    }
    for line in ["mystery {puts $c}", "interp alias {} def {} oo::copy"] {
        assert_eq!(rule_findings(&define(line), R).len(), 1, "{line}");
    }
}

/// `if 1 {...}` always runs its body.
#[test]
fn if_true_is_a_definite_write() {
    const R: &str = "possibly-unset-variable";
    clean(
        R,
        &[
            "proc p {} {if 1 {set x 1}; return $x}\n",
            "proc p {} {if {true} {set x 1}; return $x}\n",
            "proc p {c} {if {$c} {set x 1} elseif 1 {set x 2}; return $x}\n",
        ],
    );
    for src in [
        "proc p {c} {if {$c} {set x 1}; return $x}\n",
        "proc p {c} {if {$c} {} elseif 1 {set x 2}; return $x}\n",
    ] {
        assert_eq!(rule_findings(src, R).len(), 1, "src: {src:?}");
    }
}

/// A script run in a namespace may call a proc that reaches past the
/// namespace's frame (Tcl's own `namespace-old.test`). tclsh 8.6
/// runs the first row and prints `hi`.
#[test]
fn a_computed_namespace_script_may_read_the_procs_variables() {
    const R: &str = "unused-variable";
    const SHOW: &str = "namespace eval N {proc sv {v n} {upvar $n $v x; return $x}}\n";
    clean(
        R,
        &[&format!(
            "{SHOW}proc p {{n}} {{set scope hi; namespace eval ::N \"sv scope $n\"; return}}\n"
        )],
    );
    let src =
        format!("{SHOW}proc p {{}} {{set scope hi; namespace eval ::N {{sv x 1}}; return}}\n");
    assert_eq!(rule_findings(&src, R).len(), 1, "src: {src:?}");
}

/// `uplevel 0` runs its script in the frame it is in (tclsh 8.6.14: it reads
/// and writes the proc's own locals), so each gives what `eval` of the same
/// words does.
#[test]
fn uplevel_0_reads_and_writes_the_locals_it_is_among() {
    for program in [
        "proc p {} {set x 1; {run} {puts $x}}\n",
        "proc p {} {{run} {set x 1}; puts $x}\n",
        // What can't be read may use any of them.
        "proc p {s} {set x 1; {run} $s}\n",
        "proc p {s} {{run} $s; return $x}\n",
        "proc p {} {set y 1; {run} set x $y; return $x}\n",
        "proc p {} {{run} {puts $zz}}\n",
    ] {
        let found = strict_findings(&program.replace("{run}", "uplevel 0"));
        let rules = |found: &[(&'static str, String, String)]| -> Vec<&'static str> {
            found.iter().map(|f| f.0).collect()
        };
        assert_eq!(
            rules(&found),
            rules(&strict_findings(&program.replace("{run}", "eval"))),
            "{program:?}"
        );
        assert!(
            found
                .iter()
                .all(|f| f.0 != "unused-variable" || program.contains("$zz")),
            "{program:?}: {found:?}"
        );
    }
    let found = strict_findings("proc p {} {uplevel 0 {puts $zz}}\n");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "unknown-variable");
}

/// `$::name` is compared with the globals the file sets, in any scope.
#[test]
fn misspelled_qualified_globals() {
    const R: &str = "unknown-variable";
    let finding = |at: &str| {
        format!(
            "{at} can't read \"::clock_perod\": no such variable; did you mean \"::clock_period\"?"
        )
    };
    for (src, at) in [
        ("set clock_period 2\nputs $::clock_perod\n", "2:6"),
        ("set ::clock_period 2\nputs ${::clock_perod}\n", "2:6"),
        (
            "proc p {} {puts $::clock_perod}\nset clock_period 2\n",
            "1:17",
        ),
        (
            "proc p {} {incr ::clock_period; expr {$::clock_perod + 1}}\n",
            "1:39",
        ),
        ("set clock_period(a) 2\nputs $::clock_perod(a)\n", "2:6"),
        (
            "source $f\nset clock_period 2\nputs $::clock_perod\n",
            "3:6",
        ),
        // Read by a command, or set by one that isn't `set`.
        ("set clock_period 2\nputs [set ::clock_perod]\n", "2:11"),
        ("set clock_period 2\nlset ::clock_perod 0 1\n", "2:6"),
        ("set clock_period {}\ndict with ::clock_perod {}\n", "2:11"),
        (
            "foreach ::clock_period {1 2} {}\nputs $::clock_perod\n",
            "2:6",
        ),
    ] {
        check(R, src, &[&finding(at)]);
    }
    clean(
        R,
        &[
            "set clock_period 2\nputs $::clock_period\n",
            // Nothing sets the other, or only later, or as an array.
            "puts $::clock_perod\n",
            "puts $::clock_perod\nset clock_period 2\n",
            "set clock_period(a) 2\nputs $::clock_perod\n",
            // A proc's own variable, or a namespace's.
            "proc p {} {set clock_period 2; puts $::clock_perod}\n",
            "set clock_period 2\nputs $::ns::clock_perod\n",
            // More than one mention, a probe, or a tool's variable named anew.
            "set clock_period 2\nputs $::clock_perod; puts $::clock_perod\n",
            "set clock_period 2\nif {[info exists ::clock_perod]} {puts $::clock_perod}\n",
            "set clock_period 2\ncatch {puts $::clock_perod}\n",
            "set clock_period $::clock_perod\n",
            "set clock_period 2\nmy_tool {puts $::clock_perod}\n",
            "set corner a\nputs $::corners\n",
            // Two short words: a file that this one sources may set the other.
            "source $f\nset ::date 1\nputs $::data\n",
            "set ::corr 0.5\nproc p {} {puts $::curr}\n",
            "set ::max_cap 1\nputs $::max_cab\n",
        ],
    );
}

/// Of two globals that a read may misspell, the message names the same one in
/// each run.
#[test]
fn misspelled_globals_are_named_in_one_order() {
    let src = "set clock_perood 2\nset clock_period 1\nputs $::clock_perod\n";
    for _ in 0..50 {
        check(
            "unknown-variable",
            src,
            &[
                "3:6 can't read \"::clock_perod\": no such variable; did you mean \"::clock_period\"?",
            ],
        );
    }
}

/// A command plume doesn't know may set variables of its caller. Each of the
/// first rows runs in `tclsh8.6` where it does; in the others the read fails
/// whatever it does, or nothing it sets is read.
#[test]
fn an_unknown_command_may_have_run() {
    const R: &str = "unknown-variable";
    clean(
        R,
        &[
            // In the condition, before the test.
            "proc p {argv} {while {[cmdline_next argv] && [info exists opt]} {puts $opt=$val}}\n",
            "proc p {} {if {[my_tool] && [info exists x]} {puts $y}}\n",
            "proc p {c} {if {[$c] && [info exists x]} {puts $y}}\n",
            // Further down in a loop, in an earlier round.
            "proc p {l} {foreach i $l {if {[info exists x]} {puts $y}; my_tool $i}}\n",
            "proc p {l} {foreach i $l {if {1} {if {[info exists x]} {puts $y}}; if {$i} {my_tool}}}\n",
            "proc p {} {for {set i 0} {$i < 2} {incr i; my_tool} {if {[info exists x]} {puts $y}}}\n",
            "proc p {} {while {![info exists x] || $y} {my_tool}}\n",
            "proc p {} {time {if {[info exists x]} {puts $y}; my_tool} 2}\n",
            // Between the `unset` and the read.
            "proc p {fd} {set a 1; unset a; next_line $fd; puts $a}\n",
            "proc p {fd} {set a 1; while {1} {unset -nocomplain a; next_line $fd; puts $a}}\n",
            "proc p {c} {set a 1; unset a; $c; puts $a}\n",
            "proc p {} {set a 1; unset a; if {[my_tool]} {puts $a}}\n",
            "proc p {} {set a 1; unset a; puts [my_tool]$a}\n",
            // After the read, in an earlier round.
            "proc p {} {set a 1; unset a; foreach i {0 1} {if {$i} {puts $a}; my_tool}}\n",
            "proc p {} {set a 1; for {set i 0; unset a} {$i < 2} {incr i} {if {$i} {puts $a}; my_tool}}\n",
        ],
    );
    let unset = "can't read \"a\": no such variable; it is unset above";
    let unknown = "can't read \"y\": no such variable";
    for (src, finding) in [
        (
            "proc p {} {if {[info exists x] && [my_tool]} {puts $y}}\n",
            unknown,
        ),
        // The list of a loop is computed once.
        (
            "proc p {} {foreach i [expr {[info exists x] ? $y : 0}] {my_tool}}\n",
            unknown,
        ),
        // The loop is over, or is another one.
        (
            "proc p {l} {foreach i $l {if {[info exists x]} {puts $y}}; my_tool}\n",
            unknown,
        ),
        ("proc p {} {set a 1; my_tool; unset a; puts $a}\n", unset),
        ("proc p {} {set a 1; unset a; puts $a; my_tool}\n", unset),
        // Each round unsets it again.
        (
            "proc p {l} {set a 1; foreach i $l {unset -nocomplain a; puts $a; my_tool}}\n",
            unset,
        ),
        // A proc of the file that sets nothing in its caller.
        (
            "proc q {} {}\nproc p {} {set a 1; unset a; q; puts $a}\n",
            unset,
        ),
    ] {
        let read = if finding == unset { "$a" } else { "$y" };
        let at = common::position(src, src.find(read).unwrap().try_into().unwrap());
        check(R, src, &[&format!("{at} {finding}")]);
    }
}

/// Each of the first rows fails in `tclsh8.6`, and each of the others runs.
#[test]
fn reads_after_an_unset() {
    const R: &str = "unknown-variable";
    for (src, at) in [
        ("proc p {} {set a 1; unset a; puts $a}\n", "1:35"),
        (
            "proc p {a} {unset -nocomplain a; if {1} {puts $a}}\n",
            "1:47",
        ),
        (
            "proc p {l} {foreach i $l {set a $i; unset a; puts $a}}\n",
            "1:51",
        ),
    ] {
        let finding = format!("{at} can't read \"a\": no such variable; it is unset above");
        check(R, src, &[&finding]);
    }
    clean(
        R,
        &[
            "proc p {} {set a 1; puts $a; unset a}\n",
            "proc p {} {set a 1; unset a; set a 2; puts $a}\n",
            "proc p {c} {set a 1; if {$c} {unset a}; if {!$c} {puts $a}}\n",
            "proc p {} {array set a {x 1 y 2}; unset a(x); puts $a(y)}\n",
            "proc p {} {array set a {x 1 y 2}; array unset a x; puts $a(y)}\n",
            "proc p {} {set a 1; unset a; catch {puts $a}}\n",
            "proc p {} {set a 1; unset a; if {[info exists a]} {puts $a}}\n",
            "proc p {} {set a 1; unset a; my_tool a; puts $a}\n",
            "proc p {} {global a; unset a; set_a; puts $a}\n",
            "proc p {s} {set a 1; unset a; eval $s; puts $a}\n",
            "proc p {} {set i 0; unset -nocomplain a; while {$i < 2} {if {$i} {puts $a}; incr i; set a 1}}\n",
        ],
    );
}

/// `proc w {} $body` runs what plume can't read, which may set a variable of
/// its caller.
#[test]
fn a_computed_proc_body_may_reach_its_caller() {
    clean(
        "unknown-variable",
        &["proc w {} $body\nproc p {} {w; puts $v}\n"],
    );
    check(
        "unknown-variable",
        "proc w {} {}\nproc p {} {w; puts $v}\n",
        &["2:20 can't read \"v\": no such variable"],
    );
}
