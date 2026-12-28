//! `fix_all`: every fix of a text applied, from the file as it is on disk to
//! the file to write.

mod common;

use common::{REGISTRY, TCL_SOURCE, options_with};
use plume_analysis::FileContext;
use plume_lint::{Fixed, RuleSet, fix_all, lint};
use proptest::prelude::*;

/// The default rules, and those with a fix that are off by default.
fn rules() -> RuleSet {
    RuleSet::new(&["abbreviated-name", "trailing-whitespace"], &[] as &[&str]).unwrap()
}

fn run(source: &str, unsafe_fixes: bool) -> Fixed {
    fix_all(
        source,
        &REGISTRY,
        &options_with(rules()),
        &FileContext::standalone(),
        unsafe_fixes,
    )
}

#[track_caller]
fn fixes(source: &str, unsafe_fixes: bool, text: &str, applied: usize) {
    let got = run(source, unsafe_fixes);
    assert_eq!(
        got,
        Fixed {
            text: text.to_owned(),
            applied
        },
        "source: {source:?}"
    );
    assert_eq!(run(&got.text, unsafe_fixes).applied, 0, "a second run");
}

#[test]
fn safe_fixes_are_applied_alone_and_unsafe_ones_on_demand() {
    let source = "set x 1  \nputs [expr $x + 1]\n";
    fixes(source, false, "set x 1\nputs [expr $x + 1]\n", 1);
    fixes(source, true, "set x 1\nputs [expr {$x + 1}]\n", 2);
}

/// `after cancel` finds a script by its text, so nothing in one is edited.
#[test]
fn a_fix_in_a_script_that_is_cancelled_by_its_text_is_unsafe() {
    let script = "{\n    after 1 {b}\n    string len abc  \n}";
    for cancel in ["cancel", "canc"] {
        let source = format!("set x 1  \nafter 50 {script}\nafter {cancel} {script}\n");
        let kept = source.replace("set x 1  ", "set x 1");
        let fixed = run(&source, false);
        assert_eq!(
            fixed.text.replace("canc {", "cancel {"),
            kept.replace("canc {", "cancel {")
        );
    }
    let source = format!("after 50 {script}\nafter cancel {script}\n");
    assert_eq!(run(&source, true).applied, 2);
    // Cancelled by its id, or not at all.
    let source = format!("set id [after 50 {script}]\nafter cancel $id\n");
    assert_eq!(run(&source, false).applied, 2);
}

#[test]
fn touching_edits_wait_for_each_other() {
    // The abbreviation ends where the trailing white space starts.
    fixes(
        "set x abc\nstring le x  \n",
        false,
        "set x abc\nstring length x\n",
        2,
    );
}

#[test]
fn a_fix_inside_another_waits_and_makes_room_for_a_third() {
    // Braced outside, then inside, and the inner `[expr]` is then an
    // operand of an expression.
    fixes(
        "set a 1\nexpr [expr $a + 1] + 2\n",
        true,
        "set a 1\nexpr {($a + 1) + 2}\n",
        3,
    );
}

#[test]
fn line_endings_and_the_bom_outside_the_edits_stay() {
    fixes(
        "\u{feff}set x 1  \r\nputs $x \r\n",
        false,
        "\u{feff}set x 1\r\nputs $x\r\n",
        2,
    );
    fixes(
        "set x 1 \r\nputs $x \ry \n",
        false,
        "set x 1\r\nputs $x\ry\n",
        3,
    );
    // A replacement with a line break gets the first ending.
    fixes(
        "set a 1\r\nexpr {[expr {$a +\n1}] * 2}\n",
        false,
        "set a 1\r\nexpr {($a +\r\n1) * 2}\n",
        1,
    );
    fixes(
        "\u{feff}string le abc\r",
        false,
        "\u{feff}string length abc\r",
        1,
    );
}

#[test]
fn a_text_with_a_syntax_error_is_left_alone() {
    let source = "set x 1  \nputs {a\n";
    fixes(source, true, source, 0);
}

#[test]
fn an_error_in_an_expression_does_not_stop_the_others() {
    fixes(
        "set x 1  \nif {1 +} {}\n",
        false,
        "set x 1\nif {1 +} {}\n",
        1,
    );
}

#[test]
fn an_expression_that_tcl_rejects_gets_no_braces() {
    for source in ["expr if  + $a\n", "expr $a + 08\n", "if $a==b {}\n"] {
        fixes(source, true, source, 0);
    }
    fixes("expr $a + 07\n", true, "expr {$a + 07}\n", 1);
}

#[test]
fn a_silenced_finding_is_not_fixed() {
    let source = "set x 1  ;# noqa \nstring le abc ;# noqa: abbreviated-name\n";
    fixes(source, true, source, 0);
}

/// Texts put together from the pieces the fixes work on.
fn fixable() -> impl Strategy<Value = String> {
    let pieces = [
        "expr ",
        "[expr ",
        "[expr {",
        "if ",
        "while ",
        "string le ",
        "llength ",
        "set l ",
        "$a",
        "l",
        "1",
        " + ",
        " eq ",
        " ",
        "  ",
        "{",
        "}",
        "[",
        "]",
        "\"",
        ";",
        "\\",
        "\n",
        "\r\n",
        "\r",
        "#",
    ];
    prop::collection::vec(prop::sample::select(pieces.to_vec()), 0..40).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Fixing never panics, adds no syntax error, and settles.
    #[test]
    fn fixing_is_sound(s in prop_oneof![TCL_SOURCE.prop_map(|s| s), fixable()]) {
        for source in [s.clone(), format!("proc p {{a}} {{{s}}}")] {
            let options = options_with(rules());
            let syntax = |text: &str| {
                let (_, body) = plume_syntax::split_bom(text);
                let body = plume_syntax::normalize_line_endings(body);
                lint(&body, &REGISTRY, &options)
                    .iter()
                    .filter(|d| d.rule == "syntax-error" || d.rule == "expr-syntax")
                    .count()
            };
            let fixed = run(&source, true);
            prop_assert!(syntax(&fixed.text) <= syntax(&source), "{:?}", fixed.text);
            prop_assert_eq!(run(&fixed.text, true).applied, 0);
        }
    }
}
