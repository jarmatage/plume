//! Lines over the limit are broken where that changes no value.

mod common;

use common::{REGISTRY, format};
use expect_test::{Expect, expect};
use plume_fmt::FormatOptions;
use plume_fmt::verify::check;

/// `input` wrapped at `line_length` gives `expected`, which passes
/// [`check`]: it formats to itself.
#[track_caller]
fn wraps(line_length: usize, input: &str, expected: &Expect) {
    let options = FormatOptions { line_length };
    let got = format(input, &REGISTRY, options).unwrap_or_else(|e| panic!("{input:?}: {e}"));
    expected.assert_eq(&got);
    assert_eq!(check(input, &got, &REGISTRY, options), Ok(()), "{input:?}");
}

/// `input` is as it should be at `line_length`.
#[track_caller]
fn stays(line_length: usize, input: &str) {
    let options = FormatOptions { line_length };
    assert_eq!(format(input, &REGISTRY, options).as_deref(), Ok(input));
}

#[test]
fn a_command_with_options_has_one_to_a_line() {
    wraps(
        40,
        "create_clock -name clk -period 2.5 [get_ports clk] -add\n",
        &expect![[r"
            create_clock \
                -name clk \
                -period 2.5 [get_ports clk] \
                -add
        "]],
    );
    wraps(
        40,
        "    place_cells $cells $more_cells -x 1 -effort high\n",
        &expect![[r"
            place_cells $cells $more_cells \
                -x 1 \
                -effort high
        "]],
    );
    // A line of the user's own is wrapped by itself.
    wraps(
        40,
        "place_cells -x 1 -y 2 \\\n -effort high -fast -verbose -name abc\n",
        &expect![[r"
            place_cells -x 1 -y 2 \
                -effort high \
                -fast \
                -verbose \
                -name abc
        "]],
    );
}

#[test]
fn a_command_with_one_option_is_filled() {
    wraps(
        40,
        "get_cells -hier alpha beta gamma delta epsilon zeta\n",
        &expect![[r"
            get_cells -hier alpha beta gamma delta \
                epsilon zeta
        "]],
    );
    // A number isn't an option.
    wraps(
        40,
        "move_cells -10 -20 alpha beta gamma delta eps\n",
        &expect![[r"
            move_cells -10 -20 alpha beta gamma \
                delta eps
        "]],
    );
}

#[test]
fn a_line_at_the_limit_stays() {
    stays(20, "set abcdefg \"123456\"\n");
    wraps(
        20,
        "set abcdefg \"1234567\"\n",
        &expect![[r#"
        set abcdefg \
            "1234567"
    "#]],
    );
    // The ` \` counts.
    wraps(
        20,
        "list aaaa bbbb cccc dddd eeee\n",
        &expect![[r"
        list aaaa bbbb \
            cccc dddd eeee
    "]],
    );
    wraps(
        20,
        "list aaaa bbbb ccccc dddd eeee\n",
        &expect![[r"
        list aaaa bbbb \
            ccccc dddd eeee
    "]],
    );
}

#[test]
fn the_limit_counts_chars() {
    stays(20, "set éééééé \"ééééééé\"\n");
    wraps(
        20,
        "set éééééé \"ééé\" 😀😀 éé éé\n",
        &expect![[r#"
        set éééééé "ééé" \
            😀😀 éé éé
    "#]],
    );
}

#[test]
fn a_word_that_fits_on_no_line() {
    // Less than an indent shorter for going to a new line.
    stays(20, "puts \"a string of more than twenty chars\"\n");
    stays(20, "return \"a string of more than twenty chars\"\n");
    wraps(
        20,
        "set msg \"a string of more than twenty chars\"\n",
        &expect![[r#"
            set msg \
                "a string of more than twenty chars"
        "#]],
    );
    wraps(
        40,
        "    return -code error \"a string of more than forty chars, all in all\" $x\n",
        &expect![[r#"
            return -code error \
                "a string of more than forty chars, all in all" \
                $x
        "#]],
    );
    wraps(
        40,
        "log $channel [string trim {a string of more than forty chars, all in all}] $x\n",
        &expect![[r"
            log $channel [string trim \
                {a string of more than forty chars, all in all}] \
                $x
        "]],
    );
    // What can be broken inside isn't moved.
    wraps(
        20,
        "log $channel [list $first_value $second_value]\n",
        &expect![[r"
            log $channel [list \
                $first_value \
                $second_value]
        "]],
    );
    // Not in a command with a body.
    stays(20, "foreach x {a b c d e f g h i j k} {\n    foo\n}\n");
    wraps(
        20,
        "foo \"a string of more than twenty chars\" b c\n",
        &expect![[r#"
            foo "a string of more than twenty chars" \
                b c
        "#]],
    );
}

#[test]
fn a_command_substitution_is_broken_inside() {
    wraps(
        40,
        "set x [concat $first_list $second_list $third_list]\n",
        &expect![[r"
            set x [concat $first_list $second_list \
                $third_list]
        "]],
    );
    wraps(
        40,
        "set x [lsort [concat $first_list $second_list $third_list $x] ] ; set  y 1\n",
        &expect![[r"
            set x [lsort [concat $first_list \
                $second_list $third_list $x]]
            set y 1
        "]],
    );
    wraps(
        40,
        "foo {*}[concat $first_list $second_list $third_list]\n",
        &expect![[r"
            foo {*}[concat $first_list \
                $second_list $third_list]
        "]],
    );
    wraps(
        40,
        "set x [get_cells -hier -filter $first_filter -quiet abc]\n",
        &expect![[r"
            set x [get_cells \
                -hier \
                -filter $first_filter \
                -quiet abc]
        "]],
    );
    // One that is a part of a word, or in a string, is not.
    for text in [
        "set x a[concat $first_list $second_list $third]\n",
        "puts \"[concat $first_list $second_list $third]\"\n",
        "puts $a([concat $first_list $second_list $third])\n",
        "set x \"\n    [concat $first_list $second_list $third]\"\n",
    ] {
        stays(40, text);
    }
}

#[test]
fn a_command_with_a_body_is_broken_inside_its_words() {
    wraps(
        40,
        "foreach x [concat $first_list $second_list] {\n puts $x\n}\n",
        &expect![[r"
            foreach x [concat $first_list \
                $second_list] {
                puts $x
            }
        "]],
    );
    stays(20, "proc abcdefghijkl {abc defghij} {\n    return\n}\n");
    stays(20, "foo {c d e f g h i j k l}\n");
}

#[test]
fn what_is_never_wrapped() {
    for text in [
        "# a comment that is longer than the limit\n",
        "foo aaaaa bbbbb ccccc ;# noqa\n",
        "foo aaaaa bbbbb ccccc ;# NOQA: line-length\n",
        "foo aaaaa bbbbb \\\n    ccccc ddddd eeeee fffff \\\n    ggggg ;# noqa\n",
        "foo http://a.b/ bbbbb ccccc\n",
        "after 100 {foo aaaaa bbbbb ccccc}\n",
        "after 100 {\n    foo aaaaa bbbbb ccccc\n}\n",
        "set x {foo aaaaa bbbbb ccccc}\n",
        "# plume-format off\nfoo aaaaa bbbbb ccccc\n",
        "if {$aaaaaa &&& $bbbbbbb} {\n    foo\n}\n",
    ] {
        stays(20, text);
    }
}

#[test]
fn the_closer_of_a_kept_region_can_share_its_line_with_code() {
    let kept = "if {$a} {\n    # plume-format off\n  puts   x\n";
    for indent in ["", "  "] {
        let input =
            format!("{kept}{indent}}} elseif {{$first_value && $second_value}} {{\n    foo\n}}\n");
        let expected = format!(
            "{kept}{indent}}} elseif {{$first_value\n    && $second_value}} {{\n    foo\n}}\n"
        );
        let options = FormatOptions { line_length: 40 };
        let got = format(&input, &REGISTRY, options).unwrap();
        assert_eq!(got, expected);
        assert_eq!(check(&input, &got, &REGISTRY, options), Ok(()));
    }
}

#[test]
fn a_noqa_after_a_body_silences_its_last_line_only() {
    wraps(
        20,
        "if {$a} {\n foo aaaaa bbbbb ccccc\n} ;# noqa\n",
        &expect![[r"
            if {$a} {
                foo aaaaa \
                    bbbbb ccccc
            } ;# noqa
        "]],
    );
}

#[test]
fn a_trailing_comment_is_not_counted() {
    stays(20, "foo aaaaa bbbbb ;# a comment\n");
    wraps(
        20,
        "foo aaaaa bbbbb ccccc ;# a comment\n",
        &expect![[r"
        foo aaaaa bbbbb \
            ccccc ;# a comment
    "]],
    );
    stays(20, "proc f {} {# a long comment\n    foo\n}\n");
}

#[test]
fn a_limit_of_one() {
    wraps(
        1,
        "set x [foo a {b c} \"d e\"]\nif {$a && !$b} {foo b}\n",
        &expect![[r#"
            set x [foo \
                a {b c} \
                "d e"]
            if {$a
                && !$b} {
                foo b
            }
        "#]],
    );
}

#[test]
fn an_expression_is_broken_before_its_logical_operators() {
    wraps(
        40,
        "if {$first_value > 10 && $second_value || $third} {\n foo\n}\n",
        &expect![[r"
            if {$first_value > 10
                && $second_value
                || $third} {
                foo
            }
        "]],
    );
    wraps(
        40,
        "while {$first && ($second_value > 10 || $third_value < 20 || $x)} {\n foo\n}\n",
        &expect![[r"
            while {$first
                && ($second_value > 10
                || $third_value < 20
                || $x)} {
                foo
            }
        "]],
    );
    // Those in a ternary aren't of the outermost level.
    wraps(
        40,
        "set x [expr {$first && $second ? $third_value : $fourth}]\n",
        &expect![[r"
            set x [expr {$first && $second
                ? $third_value : $fourth}]
        "]],
    );
}

#[test]
fn an_expression_without_logical_operators() {
    wraps(
        40,
        "set x [expr {$first_value + $second_value * $third_value}]\n",
        &expect![[r"
            set x [expr {$first_value
                + $second_value * $third_value}]
        "]],
    );
    wraps(
        40,
        "set x [expr {[llength [concat $first_list $second_list]] > 3}]\n",
        &expect![[r"
            set x [expr {[llength \
                [concat $first_list $second_list]]
                > 3}]
        "]],
    );
    wraps(
        40,
        "set x [expr {max($first_value + $second_value, $third)}]\n",
        &expect![[r"
            set x [expr {max($first_value
                + $second_value, $third)}]
        "]],
    );
    stays(20, "expr {\"a string of more\"}\n");
}

#[test]
fn the_arguments_of_a_function_are_filled() {
    wraps(
        40,
        "set x [expr {max($first_value, $second_value, $third, $fourth)}]\n",
        &expect![[r"
            set x [expr {max($first_value,
                $second_value, $third, $fourth)}]
        "]],
    );
    // The `,` counts.
    wraps(
        20,
        "expr {max($aa, $bbbb, $c)}\n",
        &expect![[r"
            expr {max($aa,
                $bbbb, $c)}
        "]],
    );
    wraps(
        20,
        "expr {max($aa, $bbb, $cc)}\n",
        &expect![[r"
            expr {max($aa, $bbb,
                $cc)}
        "]],
    );
    // Those of a function in a function, and what fits on no line.
    wraps(
        40,
        "set x [expr {max($first_value, min($second_value, $third_value, $fourth))}]\n",
        &expect![[r"
            set x [expr {max($first_value,
                min($second_value,
                $third_value, $fourth))}]
        "]],
    );
    wraps(
        30,
        "expr {max($a, \"a string of more than thirty chars\", $b)}\n",
        &expect![[r#"
            expr {max($a,
                "a string of more than thirty chars",
                $b)}
        "#]],
    );
    wraps(
        30,
        "expr {max($a, [concat $first_list $second_list], $b)}\n",
        &expect![[r"
            expr {max($a, [concat \
                $first_list $second_list],
                $b)}
        "]],
    );
    // Without arguments, or with one, there is no `,`.
    stays(20, "expr {a_long_function($value)}\n");
    stays(20, "expr {a_long_function_name()}\n");
}

#[test]
fn an_operator_goes_before_a_comma() {
    // `&&` and `||`, around the call or in it, if they are enough.
    wraps(
        40,
        "if {$first_value > 10 && max($second, $third) > 1} {\n foo\n}\n",
        &expect![[r"
            if {$first_value > 10
                && max($second, $third) > 1} {
                foo
            }
        "]],
    );
    wraps(
        40,
        "set x [expr {max($first_value && $second_value, $third)}]\n",
        &expect![[r"
            set x [expr {max($first_value
                && $second_value, $third)}]
        "]],
    );
    // If they aren't, the `,`s of the operand follow.
    wraps(
        40,
        "if {$first && max($second_value, $third_value, $fourth) > 1} {\n foo\n}\n",
        &expect![[r"
            if {$first
                && max($second_value, $third_value,
                $fourth) > 1} {
                foo
            }
        "]],
    );
    // The operator before a call that then fits.
    wraps(
        40,
        "set x [expr {$first_value + max($second_value, $third)}]\n",
        &expect![[r"
            set x [expr {$first_value
                + max($second_value, $third)}]
        "]],
    );
}

#[test]
fn a_comma_that_is_not_an_expressions_is_no_break() {
    // Tcl reads the words of an unbraced expression before `expr` does.
    for text in [
        "expr max($first,$second)\n",
        "expr \"max($first, $second)\"\n",
        "foo {max($first, $second)}\n",
        "foo $a(first,second,third)\n",
        "expr {max($first, , $second)}\n",
    ] {
        stays(20, text);
    }
}

#[test]
fn bodies_on_a_line_are_opened() {
    wraps(
        40,
        "if {$a} {puts first} elseif {$b} {puts second} else {foo}\n",
        &expect![[r"
            if {$a} {
                puts first
            } elseif {$b} {
                puts second
            } else {
                foo
            }
        "]],
    );
    wraps(
        40,
        "proc f {} {if {$a} {return $first_value} else {return $b}}\n",
        &expect![[r"
            proc f {} {
                if {$a} {
                    return $first_value
                } else {
                    return $b
                }
            }
        "]],
    );
    wraps(
        40,
        "set y [lmap x $list {string range $x 0 end-1}]\n",
        &expect![[r"
            set y [lmap x $list {
                string range $x 0 end-1
            }]
        "]],
    );
    wraps(
        40,
        "if {[catch {some_command $argument} message]} {\n foo\n}\n",
        &expect![[r"
            if {[catch {
                some_command $argument
            } message]} {
                foo
            }
        "]],
    );
    // A comment alone on its line could be a directive.
    stays(20, "catch {# plume-format off}\n");
}

#[test]
fn the_arms_of_a_switch() {
    wraps(
        40,
        "switch $x {a {puts first} b - c {puts second}}\n",
        &expect![[r"
            switch $x {
                a {puts first}
                b -
                c {puts second}
            }
        "]],
    );
    wraps(
        40,
        "switch $x {\n a {puts first; puts second} b {puts \"third\"}\n c {puts \"a string that is long\"}\n}\n",
        &expect![[r#"
            switch $x {
                a {
                    puts first
                    puts second
                } b {puts "third"}
                c {puts "a string that is long"}
            }
        "#]],
    );
}
