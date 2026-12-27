//! Which synopsis line a call follows and which of its words the cursor's
//! word is. A row is the words of the call and the index of the word asked
//! about, which may be one past the last; the cell is the line with that
//! word in brackets.

mod common;

use common::shapes;
use expect_test::expect;
use plume_signatures::{CommandSig, Registry, SigBody};
use plume_syntax::Dialect;

fn usage(reg: &Registry, src: &str, at: usize) -> String {
    let Some(u) = reg.usage(Dialect::Tcl, &shapes(src), at) else {
        return "-".into();
    };
    let mut line = u.lines[u.active_line].clone();
    if let Some(at) = u.active {
        line.insert(at.end, ']');
        line.insert(at.start, '[');
    }
    line
}

#[test]
fn the_line_and_the_word_of_a_call() {
    let reg = Registry::bundled();
    let rows: &[(&str, usize, &str)] = &[
        ("lsearch -exact", 1, "lsearch ?options? list pattern"),
        ("lsearch -start 2 $l x", 1, "lsearch ?options? list pattern"),
        ("lsearch -start 2 $l x", 2, "lsearch ?options? list pattern"),
        ("lsearch $l", 2, "lsearch ?options? list [pattern]"),
        ("puts", 1, "puts ?-nonewline? ?channelId? [string]"),
        ("puts stdout", 1, "puts ?-nonewline? ?channelId? [string]"),
        ("puts stdout", 2, "puts ?-nonewline? ?channelId? [string]"),
        (
            "puts -nonewline",
            1,
            "puts ?[-nonewline]? ?channelId? string",
        ),
        (
            "puts -nonewline",
            2,
            "puts ?-nonewline? ?channelId? [string]",
        ),
        ("append v", 2, "append varName ?[value] value value ...?"),
        (
            "append v a b c",
            4,
            "append varName ?[value] value value ...?",
        ),
        ("after cancel", 2, "after cancel id"),
        ("after idle", 2, "after idle ?script script script ...?"),
        ("after", 1, "after ms"),
        ("incr x", 2, "incr varName ?[increment]?"),
        ("string", 1, "string option arg ?arg ...?"),
        ("string length", 2, "string length [string]"),
        ("string range $s", 3, "string range string [first] last"),
        ("string range $s 1", 4, "string range string first [last]"),
        (
            "dict for",
            2,
            "dict for {keyVariable valueVariable} dictionaryValue body",
        ),
        (
            "if {$x}",
            2,
            "if expr1 ?then? body1 elseif expr2 ?then? body2 elseif ... ?else? ?bodyN?",
        ),
        ("foreach x", 2, "foreach varname list body"),
        (
            "switch $x",
            2,
            "switch ?options? string pattern body ?pattern body ...?",
        ),
        (
            "upvar 1 a",
            3,
            "upvar ?level? otherVar myVar ?otherVar myVar ...?",
        ),
        ("variable v", 2, "variable name"),
        ("uplevel 1", 2, "uplevel ?level? arg ?arg ...?"),
        ("try {x}", 2, "try body ?handler...? ?finally script?"),
        ("lmap x", 2, "lmap varname list body"),
        (
            "dict update d",
            4,
            "dict update dictionaryVariable key varName ?key varName ...? body",
        ),
        (
            "dict filter d",
            4,
            "dict filter dictionaryValue filterType arg ?arg ...?",
        ),
        (
            "namespace upvar ns",
            4,
            "namespace upvar namespace ?otherVar myVar ...?",
        ),
        ("oo::define C", 3, "oo::define class defScript"),
        ("oo::objdefine o", 3, "oo::objdefine object defScript"),
        // What the registry doesn't know.
        ("frobnicate a", 1, "-"),
    ];
    for (src, at, expected) in rows {
        assert_eq!(usage(&reg, src, *at), *expected, "{src} at {at}");
    }
}

/// The arguments of `sig` and of its subcommands that no line of their
/// synopsis names, so that no editor can mark them.
fn unnamed(path: &str, sig: &CommandSig, out: &mut Vec<String>) {
    match &sig.body {
        SigBody::Subcommands(subs) => {
            for sub in subs {
                unnamed(&format!("{path} {}", sub.name), sub, out);
            }
        }
        SigBody::Forms(forms) => {
            let lines: Vec<Vec<&str>> = sig
                .synopsis
                .iter()
                .flat_map(|s| s.lines())
                .map(|line| {
                    line.split_whitespace()
                        .map(|word| word.trim_matches(['?', '.']))
                        .collect()
                })
                .collect();
            for form in forms {
                let missing: Vec<&str> = form
                    .args
                    .iter()
                    .map(|a| a.name.as_str())
                    .filter(|name| !lines.iter().any(|line| line.contains(name)))
                    .collect();
                if !missing.is_empty() {
                    out.push(format!("{path}: {}", missing.join(" ")));
                }
            }
        }
        SigBody::Handler(_) => {}
    }
}

/// This list only shrinks.
#[test]
fn arguments_no_synopsis_line_names() {
    let reg = Registry::bundled();
    let mut names: Vec<&str> = reg.names().collect();
    names.sort_unstable();
    let mut out = Vec::new();
    for name in names {
        if let Some(sig) = reg.get(name) {
            unnamed(name, sig, &mut out);
        }
    }
    expect![[r"
        auto_load: namespace
        case: patternBody
        chan configure: optionValue
        chan puts: nonewline
        clock add: countUnit
        close: direction
        dict create: keyValue
        dict for: keyValueVars
        dict map: keyValueVars
        dict replace: keyValue
        fconfigure: nameValue
        file attributes: optionValue
        fileevent: event
        http::config: arg
        http::formatQuery: arg
        http::geturl: arg
        interp alias: target
        interp debug: option value
        interp limit: optionValue
        namespace ensemble configure: optionValue
        oo::define::filter: arg
        oo::define::mixin: arg
        oo::define::superclass: arg
        oo::define::variable: arg
        oo::objdefine::filter: arg
        oo::objdefine::mixin: arg
        oo::objdefine::variable: arg
        package prefer: preference
        puts: nonewline
        regexp: ignored
        return: arg
        safe::interpConfigure: option
        safe::interpCreate: option
        safe::interpInit: option
        source: option
        tcl::mathfunc::atan2: arg
        tcl::mathfunc::fmod: arg
        tcl::mathfunc::hypot: arg
        tcl::mathfunc::pow: arg
        tcl::mathfunc::rand: arg
        tcl::mathop::!: arg
        tcl::mathop::%: arg
        tcl::mathop::&: arg
        tcl::mathop::*: arg
        tcl::mathop::**: arg
        tcl::mathop::+: arg
        tcl::mathop::-: arg
        tcl::mathop::/: arg
        tcl::mathop::<<: arg
        tcl::mathop::>>: arg
        tcl::mathop::^: arg
        tcl::mathop::|: arg
        tcl::mathop::~: arg
        tclPkgUnknown: arg
        tcltest::configure: arg"]]
    .assert_eq(&out.join("\n"));
}
