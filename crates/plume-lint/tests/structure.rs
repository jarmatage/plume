//! The name and definition rules (abbreviations, unknown commands,
//! redefinitions, parameter lists) and the rules on script arguments.

mod common;

use common::{diagnostics, findings_with, fixed, options_with, rule_findings};
use plume_lint::{RULES, RuleSet, Severity, lint};
use plume_signatures::Registry;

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
fn abbreviated_names() {
    const R: &str = "abbreviated-name";
    check(
        R,
        "string len $s\n",
        &["1:8 \"len\" is an abbreviation of \"length\""],
    );
    assert_eq!(fixed("string len $s\n", R), ["string length $s\n"]);
    check(
        R,
        "lsort -incr $l\n",
        &["1:7 \"-incr\" is an abbreviation of \"-increasing\""],
    );
    check(
        R,
        "dict filter $d scr {k v} {b}\n",
        &["1:16 \"scr\" is an abbreviation of \"script\""],
    );
}

#[test]
fn abbreviated_names_abstain() {
    clean(
        "abbreviated-name",
        &[
            "string length $s\n",
            "unset -nocomp x\n",
            "puts -nonew x\n",
            "string l $s\n",
            "lsort -incr\n",
            "proc ::lsort {args} {}\nlsort -incr $l\n",
        ],
    );
}

#[test]
fn unknown_commands() {
    const R: &str = "unknown-command";
    check(R, "foo a\n", &["1:1 unknown command \"foo\""]);
    check(R, "foo\nsource x.tcl\n", &["1:1 unknown command \"foo\""]);
    check(
        R,
        "proc main {} {helper}\nmain\n",
        &["1:15 unknown command \"helper\""],
    );
    check(
        R,
        "package require http\nfoo\n",
        &["2:1 unknown command \"foo\""],
    );
}

#[test]
fn misspelled_commands() {
    const R: &str = "unknown-command";
    for (name, meant) in [
        ("braek", "break"),
        ("clsoe", "close"),
        ("foreahc", "foreach"),
        ("retrun", "return"),
        ("lapend", "lappend"),
        ("putss", "puts"),
        ("regex", "regexp"),
        ("lindxe", "lindex"),
        ("pacakge", "package"),
        ("sorce", "source"),
        ("stirng", "string"),
    ] {
        check(
            R,
            &format!("{name} a\n"),
            &[&format!(
                "1:1 unknown command \"{name}\"; did you mean \"{meant}\"?"
            )],
        );
    }
    check(
        R,
        "proc p {} {\n    while 1 {braek}\n}\n",
        &["2:14 unknown command \"braek\"; did you mean \"break\"?"],
    );
}

/// A name that isn't surely a misspelling is reported as any unknown
/// command, in `strict` only.
#[test]
fn commands_with_names_of_their_own() {
    for name in [
        // A built-in with another end is often its wrapper.
        "putsx", "puts2", "puts_", "execs", "evals", "lsorted", "renames", "procs",
        // Of other tools, and of later versions of Tcl.
        "edit", "fill", "flash", "chain", "clone", "alter", "upload", "lseq", "execl", "times",
        // Short, another first letter, letter case, more than one slip.
        "sett", "pus", "map", "search", "forEach", "brk", "lapendd",
    ] {
        let src = format!("proc helper {{}} {{}}\n{name} a\n");
        check(
            "unknown-command",
            &src,
            &[&format!("2:1 unknown command \"{name}\"")],
        );
        assert_eq!(common::findings(&src), [] as [&str; 0], "{name}");
    }
    // The file asks whether the command is there.
    let src = "if {[info commands lmpa] ne {}} {lmpa x {1 2} {}}\n";
    assert_eq!(common::findings(src), [] as [&str; 0]);
}

/// After a command that may define others, a misspelled built-in is a warning,
/// which `standard` has too.
#[test]
fn misspelled_commands_after_a_stop() {
    let severities = |src: &str, mode| {
        let set = RuleSet::for_mode(mode, &[] as &[&str], &[] as &[&str]).unwrap();
        let mut found = common::diagnostics(src, &options_with(set));
        found.retain(|d| d.rule == "unknown-command");
        found
            .into_iter()
            .map(|d| (d.severity, d.message))
            .collect::<Vec<_>>()
    };
    let message = "unknown command \"braek\"; did you mean \"break\"?".to_owned();
    for (src, severity) in [
        ("braek\n", Severity::Error),
        ("source x.tcl\nbraek\n", Severity::Warning),
        ("load libx.so\nbraek\n", Severity::Warning),
        ("proc p {} {braek}\nsource $f\np\n", Severity::Warning),
    ] {
        for mode in [plume_lint::Mode::Standard, plume_lint::Mode::Strict] {
            let expected = [(severity, message.clone())];
            assert_eq!(severities(src, mode), expected, "{src}");
        }
        assert_eq!(severities(src, plume_lint::Mode::Minimal), [], "{src}");
    }
    clean(
        "unknown-command",
        &[
            // Any other name, one called twice, asked for or caught, and a
            // file that handles unknown commands.
            "source $f\nfoo\n",
            "source $f\nlength $v\n",
            "source $f\nputsx a\n",
            "source $f\nbraek\nbraek\n",
            "source $f\nif {[info commands braek] ne {}} {braek}\n",
            "source $f\ncatch {braek}\n",
            "source $f\nproc unknown args {}\nbraek\n",
            "source $f\nproc $name {} {}\nbraek\n",
            "source $f\nmy_tool {braek}\n",
        ],
    );
}

/// `set` is too short to be told by a name alone: its variable has to be one
/// that the scope uses.
#[test]
fn misspelled_set() {
    const R: &str = "unknown-command";
    for (src, at, name) in [
        ("ste period 2\nputs $period\n", "1:1", "ste"),
        ("set period 1\nsett period 2\n", "2:1", "sett"),
        ("source $f\nst period 2\nputs $period\n", "2:1", "st"),
        (
            "proc p {n} {\n    swt n 2\n    return $n\n}\n",
            "2:5",
            "swt",
        ),
        ("ste d(a) 2\nputs $d(a)\n", "1:1", "ste"),
    ] {
        let finding = format!("{at} {R} unknown command \"{name}\"; did you mean \"set\"?");
        let mut found = common::findings(src);
        found.retain(|f| f.contains(R));
        assert_eq!(found, [finding], "{src}");
    }
    for src in [
        // No variable of the scope, or not the words of a `set`.
        "ste period 2\n",
        "ste period 2\nproc p {period} {puts $period}\n",
        "ste period\nputs $period\n",
        "ste period 2 3\nputs $period\n",
        "ste $period 2\n",
        // Names of their own, more than once, or no slip.
        "sel period 2\nputs $period\n",
        "sta period 2\nputs $period\n",
        "SET period 2\nputs $period\n",
        "get period 2\nputs $period\n",
        "ste period 2\nste period 3\nputs $period\n",
        "proc ste {n v} {}\nste period 2\nputs $period\n",
        "source $f\ncatch {ste period 2}\nputs $period\n",
    ] {
        let mut found = common::findings(src);
        found.retain(|f| f.contains(R));
        assert_eq!(found, [] as [&str; 0], "{src}");
    }
}

#[test]
fn misspelled_commands_abstain() {
    clean(
        "unknown-command",
        &[
            "proc braek {} {}\nbraek\n",
            "interp alias {} braek {} break\nbraek\n",
            "proc unknown args {}\nbraek\n",
            "proc my_tool body {}\nmy_tool {braek}\n",
            "if 0 {braek}\n",
            "set x braek\n",
        ],
    );
}

#[test]
fn misspelled_procs() {
    const R: &str = "misspelled-proc";
    for (procs, call, meant) in [
        (
            "proc report_summary {} {}",
            "report_sumary",
            "report_summary",
        ),
        (
            "proc report_summary {} {}",
            "report_summray a b",
            "report_summary",
        ),
        ("proc run_placement {} {}", "run_plasement", "run_placement"),
        ("proc helper {} {}", "helpr", "helper"),
        ("proc doRoute {} {}", "doRuote", "doRoute"),
        ("proc flow::helper {} {}", "flow::helpr", "flow::helper"),
        (
            "namespace eval flow {proc helper {} {}}",
            "namespace eval flow {helpr}",
            "helper",
        ),
        // A computed variable name defines no command.
        ("proc helper {} {}\nset $k $v", "helpr", "helper"),
    ] {
        let src = format!("{procs}\n{call}\n");
        let name = if call.contains("eval") {
            "helpr"
        } else {
            call.split(' ').next().unwrap()
        };
        let at = common::position(&src, src.find(name).unwrap().try_into().unwrap());
        let finding = format!("{at} {R} unknown command \"{name}\"; did you mean \"{meant}\"?");
        let mut found = common::findings(&src);
        found.retain(|f| !f.contains(" dollar-in-name "));
        assert_eq!(found, [finding.as_str()], "{src}");
        // Every rule: one finding for the call.
        let of_call = |set: RuleSet| -> Vec<String> {
            let mut found = findings_with(&src, &options_with(set));
            found.retain(|f| f.contains("unknown command"));
            found
        };
        let strict = |ignore: &[&str]| {
            RuleSet::for_mode(plume_lint::Mode::Strict, &[] as &[&str], ignore).unwrap()
        };
        assert_eq!(of_call(strict(&[])), [finding.as_str()], "{src}");
        assert_eq!(
            of_call(strict(&[R])),
            [format!("{at} unknown-command unknown command \"{name}\"")],
            "{src}"
        );
    }
}

#[test]
fn misspelled_procs_abstain() {
    clean(
        "misspelled-proc",
        &[
            // A tool's command beside its wrapper.
            "proc get_cells {} {}\nget_cell x\n",
            "proc report_timings {} {}\nreport_timing\n",
            "proc report_timing_all {} {}\nreport_timing\n",
            "proc my_report_timing {} {}\nreport_timing\n",
            "proc write_sdf2 {} {}\nwrite_sdf\n",
            "proc write_sdf {} {}\nwrite_sdc\n",
            "proc set_block {} {}\nset_clock a\n",
            "proc report_stack {} {}\nreport_slack\n",
            "proc place_cells {} {}\nplace_cello\n",
            // More than once, or a word of the file.
            "proc report_summary {} {}\nreport_sumary\nreport_sumary\n",
            "proc report_summary {} {}\n# report_sumary is the tool's\nreport_sumary\n",
            "proc report_summary {} {}\nset sumary 1\nreport_sumary\n",
            "proc report_summary {} {}\nif {[info commands report_sumary] ne {}} {report_sumary}\n",
            // A built-in is nearer.
            "proc foreach2 {} {}\nforeahc x {} {}\n",
            // Words of their own.
            "proc flush_x {} {}\nproc clean {} {}\nclear\n",
            // Another namespace's proc isn't what the call would run.
            "proc flow::helper {} {}\nnamespace eval other {helpr}\n",
            // The tool's command that the proc wraps, or that a catch probes
            // for.
            "proc report_sumary {x} {\n    report_summary -net $x\n}\n",
            "proc report_sumary {x} {\n    foreach y $x {report_summary $y}\n}\n",
            "proc report_summary {x} {}\nif {[catch {report_sumary top}]} {report_summary top}\n",
            "proc report_summary {x} {}\ntry {report_sumary} on error {} {report_summary top}\n",
            // Plurals of words, and other spellings.
            "proc get_sizes {} {}\nget_sites\n",
            "proc remove_filters {} {}\nremove_fillers\n",
            "proc analyse_power {} {}\nanalyze_power\n",
            // A comment written for 0.1.0, which had one rule for both.
            "proc report_summary {} {}\nreport_sumary ;# noqa: unknown-command\n",
            // What `unknown-command` leaves alone.
            "proc report_summary {} {}\nproc unknown args {}\nreport_sumary\n",
            "proc report_summary {} {}\nproc report_$x {} {}\nreport_sumary\n",
            "proc report_summary {} {}\ninterp alias {} report_sumary {} x\nreport_sumary\n",
            "proc report_summary {} {}\nproc my_tool body {}\nmy_tool {report_sumary}\n",
            "proc report_summary {} {}\nif 0 {report_sumary}\n",
            "proc report_summary {} {}\n$report_sumary\n",
        ],
    );
}

/// Code that plume can't read is as unlikely to define such a name as a tool.
#[test]
fn misspelled_procs_after_a_stop() {
    for (src, at) in [
        (
            "proc report_summary {} {}\nsource $f\nreport_sumary\n",
            "3:1",
        ),
        (
            "proc report_summary {} {}\nload libx.so\nreport_sumary\n",
            "3:1",
        ),
        (
            "proc report_summary {} {}\nproc p {} {report_sumary}\nsource $f\np\n",
            "2:12",
        ),
    ] {
        let finding =
            format!("{at} unknown command \"report_sumary\"; did you mean \"report_summary\"?");
        check("misspelled-proc", src, &[&finding]);
    }
    clean(
        "misspelled-proc",
        &[
            "proc report_summary {} {}\nsource $f\nreport_sumary\nreport_sumary\n",
            "proc report_summary {} {}\nsource $f\ncatch {report_sumary}\n",
            "proc report_summary {} {}\nsource $f\nproc unknown args {}\nreport_sumary\n",
            "proc report_timing_all {} {}\nsource $f\nreport_timing\n",
        ],
    );
}

/// An `else` that starts a command, whatever may define commands before it.
#[test]
fn stray_else() {
    let finding = |at: &str, name: &str| {
        format!(
            "{at} unknown-command unknown command \"{name}\"; it must be on the line of the \"}}\" that ends the \"if\" body"
        )
    };
    for (src, expected) in [
        (
            "if {$x} {\n    a\n}\nelse {\n    b\n}\n",
            vec![("4:1", "else")],
        ),
        (
            "if {$x} {a}\n# otherwise\n\nelse {b}\n",
            vec![("4:1", "else")],
        ),
        ("if {$x} {a}; else {b}\n", vec![("1:14", "else")]),
        ("if {$x} {a} else {b}\nelse {c}\n", vec![("2:1", "else")]),
        (
            "if {$x} {a}\nelseif {$y} {b}\nelse {c}\n",
            vec![("2:1", "elseif"), ("3:1", "else")],
        ),
        (
            "proc p {x} {\n    if {$x} {a}\n    else {b}\n}\n",
            vec![("3:5", "else")],
        ),
        (
            "source $f\nproc p {x} {\n    if {$x} {a}\n    else {b}\n}\nif {$x} {a}\nelse {b}\n",
            vec![("4:5", "else"), ("7:1", "else")],
        ),
        (
            "package require Tk\nif {$x} {a}\nelse {b}\n",
            vec![("3:1", "else")],
        ),
    ] {
        let expected: Vec<String> = expected.iter().map(|(at, n)| finding(at, n)).collect();
        assert_eq!(common::findings(src), expected, "{src}");
    }
    let quiet = [
        "if {$x} {a} \\\nelse {b}\n",
        "proc else {body} {}\nif {$x} {a}\nelse {b}\n",
        "interp alias {} else {} my_else\nif {$x} {a}\nelse {b}\n",
        "proc unknown args {}\nif {$x} {a}\nelse {b}\n",
        "proc ::t::if args {}\nnamespace eval t {\n    if {$x} {a}\n    else {b}\n}\n",
        "proc my_tool body {}\nmy_tool {\n    if {$x} {a}\n    else {b}\n}\n",
        // Of no `if`: any unknown command.
        "while {$x} {a}\nelse {b}\n",
        "else {b}\n",
        "if {$x} {a}\nputs x\nelse {b}\n",
        "if {$x} {a}\nset y [else {b}]\n",
    ];
    for src in quiet {
        let mut found = common::findings(src);
        found.retain(|f| f.contains(" unknown-command "));
        assert_eq!(found, [] as [&str; 0], "{src}");
    }
}

#[test]
fn unknown_command_is_off_by_default() {
    assert_eq!(common::findings("foo a\n"), [] as [&str; 0]);
}

#[test]
fn unknown_commands_abstain() {
    clean(
        "unknown-command",
        &[
            "proc foo {} {}\nfoo\n",
            "oo::class create C\nC create obj\nobj m\nC new\n",
            "source x.tcl\nfoo\n",
            "package require mylib\nfoo\n",
            "package require http\nhttp::geturl x\n",
            "$cmd a\n",
            "proc unknown {args} {}\nfoo\n",
            "foo\nproc unknown {args} {}\n",
            "interp alias {} foo {} bar\nfoo\n",
            "rename a foo\nfoo\n",
            "namespace import ::other::*\nfoo\n",
            "namespace eval ns {proc foo {} {}}\nns::foo\n",
            "namespace eval ns {proc foo {} {}; foo}\n",
            "load libx.so\nfoo\n",
            "proc main {} {helper}\nsource helpers.tcl\nmain\n",
            "source helpers.tcl\nproc main {} {helper}\nmain\n",
            "auto_load foo\nfoo\n",
            "interp alias {} foo {} $t\nbar\n",
            "namespace eval ns {namespace ensemble create}\nns x\n",
            "proc ::a::foo {} {}\na::foo\n",
            "dict create a 1\nrename x y\n",
            "oo::class create C\nC create obj\nobj m\n",
            "proc $name {} {}\nfoo\n",
            "proc setup {} {proc $::name {} {}}\nfoo\n",
            "rename a $b\nfoo\n",
            "namespace eval ::tcl {prefix longest {a b} a}\n",
            "coroutine gen apply {{} {yield 1}}\ngen\n",
            "interp create -safe sb\nsb eval {set a 1}\n",
            "interp create -safe -- -sb\n-sb eval {set a 1}\n",
            "package require opt\ntcl::OptProc myopt {{-x}} {return}\nmyopt -x\n",
            "safe::interpCreate child -nested 1\nchild eval {set a 1}\n",
        ],
    );
}

#[test]
fn redefined_builtin_skips_user_signatures() {
    // A project's own signature file describes its own procs; a re-signed
    // built-in is still a built-in.
    let mut registry = Registry::bundled();
    registry
        .add_toml(
            "[[command]]\nname = \"team::report\"\nargs = [{ name = \"path\" }]\n\n\
             [[command]]\nname = \"puts\"\nargs = [{ name = \"string\" }]\n",
            "sigs/team.toml",
        )
        .unwrap();
    let options = options_with(RuleSet::only("redefined-builtin"));
    let found = |src: &str| -> Vec<String> {
        lint(src, &registry, &options)
            .into_iter()
            .map(|d| d.message)
            .collect()
    };
    assert_eq!(
        found("namespace eval team {\n    proc report {path} {}\n}\n"),
        Vec::<String>::new()
    );
    assert_eq!(
        found("proc puts {s} {}\n"),
        ["proc redefines the known command \"puts\""]
    );
}

#[test]
fn redefined_builtins() {
    const R: &str = "redefined-builtin";
    check(
        R,
        "proc set {a} {}\n",
        &["1:6 proc redefines the known command \"set\""],
    );
    check(
        R,
        "proc ::lsort {args} {}\n",
        &["1:6 proc redefines the known command \"lsort\""],
    );
    check(
        R,
        "proc http::geturl {u} {}\n",
        &["1:6 proc redefines the known command \"http::geturl\""],
    );
    // TclOO's are in `::oo::Helpers`: a global proc is another command.
    clean(
        R,
        &[
            "proc next {} {return 5}\nputs [next]\n",
            "proc ::self {} {}\nproc nextto {} {}\nproc my {} {}\n",
        ],
    );
    clean(
        R,
        &[
            "namespace eval cfg {proc set {k v} {}}\n",
            "proc myset {} {}\n",
            "if {[info commands lassign] eq {}} {proc lassign {l args} {}}\n",
            "proc outer {} {proc set {a} {}}\n",
            // The rename-wrap idiom: the proc replaces a command that is
            // gone, and calls it by its new name.
            "rename exit __exit\nproc exit {{c 0}} {cleanup; __exit $c}\n",
            "rename ::exit ::__exit\nproc exit {{c 0}} {__exit $c}\n",
            "rename puts {}\nproc ::puts {args} {}\n",
            "namespace eval :: {rename exit __exit}\nproc exit {} {__exit}\n",
            // A guard that returns early makes what follows conditional
            // (tcllib's `try/throw.tcl`).
            "if {[llength [info commands throw]]} return\nproc throw {c m} {}\n",
            "if {[info commands throw] ne {}} {return}\nproc throw {c m} {}\n",
            "if {$x} {\n    set y 1\n    return\n}\nproc throw {c m} {}\n",
        ],
    );
    // A return in a proc body or after the proc ends nothing before it.
    check(
        R,
        "proc p {x} {if {$x} return}\nproc throw {c m} {}\nif {$x} return\n",
        &["2:6 proc redefines the known command \"throw\""],
    );
    // Nor does a `return` that doesn't end the file, or one that fails it.
    for guard in [
        "catch {return}",
        "catch {if {$x} return}",
        "catch {namespace eval n {if {$x} return}}",
        "interp eval $i {if {$x} return}",
        "interp eval $i {if {$x} {return}}",
        "if 0 return",
        "if 0 {return}",
        "if 0 {if {$x} return}",
        "if 1 {} else return",
        "if {$x} {return -code error nope}",
        "if {$x} {return -code 1 nope}",
    ] {
        check(
            R,
            &format!("{guard}\nproc throw {{c m}} {{}}\n"),
            &["2:6 proc redefines the known command \"throw\""],
        );
    }
    // Only a rename of the proc's own name, before it, counts.
    check(
        R,
        "rename puts _puts\nproc exit {} {}\n",
        &["2:6 proc redefines the known command \"exit\""],
    );
    check(
        R,
        "proc exit {} {}\nrename exit __exit\n",
        &["1:6 proc redefines the known command \"exit\""],
    );
}

#[test]
fn redefined_procs() {
    const R: &str = "proc-redefined";
    check(
        R,
        "proc p {a} {}\nproc p {a b} {}\n",
        &["2:6 proc \"p\" is redefined with different parameters (first defined on line 1)"],
    );
    check(
        R,
        "proc p {a} {}\nnamespace eval :: {proc p {b} {}}\n",
        &["2:25 proc \"p\" is redefined with different parameters (first defined on line 1)"],
    );
    clean(
        R,
        &[
            "proc p {a} {}\nproc p {a} {}\n",
            "proc p a {}\nproc p {a} {}\n",
            "proc p {a} {}\nif {$x} {proc p {a b} {}}\n",
            "proc p {a} {}\nnamespace eval ns {proc p {} {}}\n",
            "if {$x} {proc p {a} {}}\nproc p {a b} {}\n",
            "proc p {a} {}\nproc p $params {}\n",
            "proc p {a} {}\nrename p p_orig\nproc p {args} {}\n",
            "proc p {a} {}\nrename ::p p_orig\nproc p {args} {}\n",
            "namespace eval ns {proc p {a} {}\nrename p p_orig\nproc p {args} {}}\n",
        ],
    );
}

#[test]
fn parameter_lists() {
    const R: &str = "proc-params";
    check(
        R,
        "proc p {args a} {}\n",
        &["1:9 \"args\" is only special as the last parameter"],
    );
    check(
        R,
        "proc p {{a 1} b} {}\n",
        &["1:15 parameter \"b\" has no default but follows a parameter with one"],
    );
    check(
        R,
        "proc p {{args 1}} {}\n",
        &["1:9 \"args\" can't have a default"],
    );
    check(R, "proc p {a a} {}\n", &["1:11 duplicate parameter \"a\""]);
    check(
        R,
        "proc p {{a b c}} {}\n",
        &["1:9 too many fields in argument specifier \"a b c\""],
    );
    check(R, "proc p {{}} {}\n", &["1:9 argument with no name"]);
    check(
        R,
        "proc p {a(x)} {}\n",
        &["1:9 formal parameter \"a(x)\" is an array element"],
    );
    check(
        R,
        "proc p {a::b} {}\n",
        &["1:9 formal parameter \"a::b\" is not a simple name"],
    );
    check(
        R,
        "oo::class create C {method m {a a} {}}\n",
        &["1:33 duplicate parameter \"a\""],
    );
    check(
        R,
        "apply {{x x} {}} 1\n",
        &["1:11 duplicate parameter \"x\""],
    );
}

#[test]
fn parameter_lists_abstain() {
    clean(
        "proc-params",
        &[
            "proc p {a {b 1} args} {}\n",
            "proc p args {}\n",
            "proc p {} {}\n",
            "proc p $params {}\n",
            "proc p {{a 1} {b 2}} {}\n",
            "proc p {{a 1} args} {}\n",
            "oo::class create C {\n    constructor {a {b 1}} {}\n    method m args {}\n}\n",
            "apply {{x {y 1}} {list $x $y}} 1\n",
            "apply {x} 1\n",
        ],
    );
}

#[test]
fn invalid_params_are_errors() {
    let options = options_with(RuleSet::only("proc-params"));
    let got = diagnostics("proc p {{a b c}} {}\n", &options);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].severity, Severity::Error);
    let got = diagnostics("proc p {a a} {}\n", &options);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].severity, Severity::Warning);
}

#[test]
fn dynamic_code() {
    const R: &str = "dynamic-code";
    const M: &str = "script is only known at runtime, so it can't be checked";
    check(
        R,
        "proc p {c} {set b x; if {$c} $b}\n",
        &[&format!("1:30 {M}")],
    );
    check(R, "eval $cmd\n", &[&format!("1:6 {M}")]);
    check(R, "catch $script\n", &[&format!("1:7 {M}")]);
    check(R, "switch $x $arms\n", &[&format!("1:11 {M}")]);
    check(R, "apply $f 1\n", &[&format!("1:7 {M}")]);
    check(R, "catch [get_body]\n", &[&format!("1:7 {M}")]);
    check(R, "catch [list a; get_body]\n", &[&format!("1:7 {M}")]);
    check(R, "catch [get_body [list a]]\n", &[&format!("1:7 {M}")]);
}

#[test]
fn dynamic_code_abstains() {
    clean(
        "dynamic-code",
        &[
            "proc p {body} {uplevel 1 $body}\n",
            "proc p {body} {catch $body}\n",
            "proc p {args} {catch $args}\n",
            "eval [list puts $x]\n",
            "catch [list puts $x] r\n",
            "uplevel 1 [list ::catch [list ::rename $p {}] [lindex $a 0]]\n",
            "after 100 $cb\n",
            "after idle $cb\n",
            "uplevel #0 $cb\n",
            "if {$c} {puts a}\n",
            "if $c {puts a}\n",
            "if {$c} break\n",
            // Another finding's: the body isn't braced.
            "if {$x} \"puts $y\"\n",
            "if {$x} puts$y\n",
            // Not a single script.
            "eval $a $b\n",
            "eval {*}$cmd\n",
        ],
    );
    // Only a parameter of the enclosing proc is passed through, not an
    // element of it.
    for src in [
        "proc p {a} {proc q {b} {catch $a}}\n",
        "proc p {body} {catch $body(x)}\n",
    ] {
        assert_eq!(rule_findings(src, "dynamic-code").len(), 1, "src: {src:?}");
    }
    clean(
        "dynamic-code",
        &["proc ::list {args} {}\ncatch [list a]\n", "catch [list]\n"],
    );
}

#[test]
fn unbraced_bodies() {
    const R: &str = "unbraced-body";
    const M: &str = "body is not braced, so its substitutions happen before it runs";
    check(R, "if {$x} \"puts $y\"\n", &[&format!("1:9 {M}")]);
    check(R, "foreach i $l \"puts $i\"\n", &[&format!("1:14 {M}")]);
    check(
        R,
        "switch $x a \"puts a\" b {puts b}\n",
        &[&format!("1:13 {M}")],
    );
    check(R, "if {$x} puts$y\n", &[&format!("1:9 {M}")]);
    check(R, "eval \"puts $y\"\n", &[&format!("1:6 {M}")]);
    check(R, "switch $x \"a {puts $y}\"\n", &[&format!("1:11 {M}")]);
}

#[test]
fn unbraced_bodies_abstain() {
    clean(
        "unbraced-body",
        &[
            "if {$x} {puts $y}\n",
            "after 100 \"puts $x\"\n",
            "after idle \"puts $x\"\n",
            "uplevel #0 \"set x $y\"\n",
            "if {$x} break\n",
            "if {$x} $body\n",
            "if {$x} [get_body]\n",
            "if {$x} {puts $y} else {puts $z}\n",
            "puts \"a $b\"\n",
            "set cmd \"puts $x\"\n",
            "proc ::if {a b} {}\nif {$x} \"puts $y\"\n",
        ],
    );
}

#[test]
fn eval_concat() {
    const R: &str = "eval-concat";
    const M: &str = "concatenates its arguments into one script; use {*} or [list ...] instead";
    check(R, "eval $cmd $args\n", &[&format!("1:1 eval {M}")]);
    check(R, "uplevel 1 $cmd $arg\n", &[&format!("1:1 uplevel {M}")]);
    check(R, "eval exec $cmd\n", &[&format!("1:1 eval {M}")]);
    check(R, "uplevel $lvl $a $b\n", &[&format!("1:1 uplevel {M}")]);
    check(R, "uplevel #0 set x $v\n", &[&format!("1:1 uplevel {M}")]);
    check(R, "uplevel set x $v\n", &[&format!("1:1 uplevel {M}")]);
    check(
        R,
        "proc p {} {\n    eval a {b c}\n}\n",
        &[&format!("2:5 eval {M}")],
    );
}

#[test]
fn eval_concat_abstains() {
    clean(
        "eval-concat",
        &[
            "eval $cmd\n",
            "eval {puts a}\n",
            "eval\n",
            "eval [list puts $x]\n",
            "eval {*}$cmd\n",
            "eval $cmd {*}$args\n",
            // The words are lists, and a concatenation of lists is a list.
            "eval [list exec] $cmd\n",
            "eval $handler [list $sock $token]\n",
            "uplevel 1 $original [list a b]\n",
            "uplevel 1 [list set x 1]\n",
            "uplevel #0 {set x 1}\n",
            "uplevel $cmd\n",
            "uplevel 1 $cmd\n",
            // `uplevel level script` or `uplevel script arg`: can't tell.
            "uplevel $a $b\n",
            "uplevel 1 {*}$cmd\n",
            "proc ::eval {args} {}\neval a b\n",
            "namespace eval ns a b\n",
        ],
    );
}

#[test]
fn suspicious_switches() {
    const R: &str = "suspicious-switch";
    check(
        R,
        "switch $x {\n    # c\n    a {}\n}\n",
        &["2:5 \"#\" starts a pattern here, not a comment"],
    );
    check(
        R,
        "switch $x {a {puts a} b -}\n",
        &["1:25 last body is \"-\", which falls through to nothing"],
    );
    check(
        R,
        "switch $x a {} b -\n",
        &["1:18 last body is \"-\", which falls through to nothing"],
    );
    check(
        R,
        "switch $x {a {} others {}}\n",
        &["1:17 pattern \"others\" is a literal; use \"default\" for the catch-all"],
    );
    check(
        R,
        "switch $x a {} others {}\n",
        &["1:16 pattern \"others\" is a literal; use \"default\" for the catch-all"],
    );
    check(
        R,
        "switch abc {a {}}\n",
        &["1:8 switch string is a constant"],
    );
    check(
        R,
        "switch -glob -- abc {a {}}\n",
        &["1:17 switch string is a constant"],
    );
    check(
        R,
        "switch $x {\n    # a comment\n    a {}\n}\n",
        &["2:5 \"#\" starts a pattern here, not a comment"],
    );
    check(
        R,
        "switch $x {\n    a {}\n    # b\n}\n",
        &["3:5 \"#\" starts a pattern here, not a comment"],
    );
    check(
        R,
        "switch $x {\n    a {} b -\n}\n",
        &["2:12 last body is \"-\", which falls through to nothing"],
    );
}

#[test]
fn suspicious_switches_abstain() {
    clean(
        "suspicious-switch",
        &[
            "switch -- $x {a - b {puts}}\n",
            "switch $x {default {}}\n",
            "switch -glob -- $x {#* {}}\n",
            "switch $x {a {} b {}}\n",
            "switch $x {a {} others {} default {}}\n",
            "switch $x {others {} a {}}\n",
            "switch $x {a - b {}}\n",
            "switch $x $arms\n",
            "switch $x {a {} #b {}}\n",
            "switch $x {#a -  b {}}\n",
            "switch $x {{#a} {}}\n",
            "switch [get] {a {}}\n",
            "switch $x {a {} b $body}\n",
            "switch $x {a}\n",
            "switch $x {a {} b}\n",
            "switch {*}$args\n",
            "proc ::switch {args} {}\nswitch abc {a {}}\n",
        ],
    );
}

/// No rule reports anything in an arm of `if` that Tcl never runs, a
/// syntax error included.
#[test]
fn never_run_if_arms_give_no_findings_of_any_rule() {
    let names: Vec<&str> = RULES.iter().map(|r| r.name).collect();
    let options = options_with(RuleSet::new(&names, &["unknown-command"]).unwrap());
    for src in [
        "if 0 {set x \"abc}\n",
        "if 0 {puts [x}\n",
        "if 0 {proc f {} {set x \"abc}}\n",
        "if 1 {} else {set x \"abc}\n",
        "if 1 {} elseif {[x} {} else {}\n",
        "if 0 {\n    # a \\\n    llength\n    expr {1 +}  \n    eval \"a $b\"\n}\n",
    ] {
        assert_eq!(findings_with(src, &options), [] as [&str; 0], "{src:?}");
    }
    // A syntax error in an arm that may run is still one, and so is a
    // never-run arm with no close-brace.
    for src in [
        "if 0 {set x 1\n",
        "if 1 {set x \"abc}\n",
        "if {1 == 2} {set x \"abc}\n",
        "if 0 {} else {set x \"abc}\n",
    ] {
        assert_eq!(rule_findings(src, "syntax-error").len(), 1, "{src:?}");
    }
}

/// Nothing in a never-run arm is a fact about the file.
#[test]
fn never_run_if_arms_define_nothing() {
    // The call is not checked against a proc that is never defined.
    assert_eq!(
        rule_findings("if 0 {proc q {a} {}}\nq 1 2\n", "command-args"),
        [] as [&str; 0]
    );
    // Nor does it shadow the bundled command.
    assert_eq!(
        rule_findings("if 0 {proc llength {} {}}\nllength\n", "command-args"),
        ["2:1 wrong # args: should be \"llength list\""]
    );
}

/// Joining bare literal words changes nothing: tclsh 8.6 runs
/// `uplevel 1 namespace current`, and gives `wrong # args` for `uplevel 1
/// set x {a b}`.
#[test]
fn literal_eval_words() {
    const R: &str = "eval-concat";
    clean(
        R,
        &[
            "proc p {} {uplevel 1 namespace current}\n",
            "eval set x 1\n",
            "uplevel #0 set x 1\n",
        ],
    );
    for src in [
        "proc p {} {uplevel 1 set x {a b}}\n",
        "proc p {} {uplevel 1 set x \"a;b\"}\n",
        "eval set x a\\ b\n",
        "eval set x $y\n",
    ] {
        assert_eq!(rule_findings(src, R).len(), 1, "src: {src:?}");
    }
}

/// msgcat's man page lets an application redefine `mcunknown`.
#[test]
fn mcunknown_is_a_hook() {
    const R: &str = "redefined-builtin";
    clean(
        R,
        &[
            "proc ::msgcat::mcunknown {locale src args} {}\n",
            "namespace eval msgcat {proc mcunknown {args} {}}\n",
        ],
    );
    assert_eq!(rule_findings("proc msgcat::mc {args} {}\n", R).len(), 1);
}
