//! The tokens of a file. A snapshot line is `line:column text kind`, then
//! the modifiers.

mod common;

use common::{REGISTRY, model};
use expect_test::{Expect, expect};
use plume_analysis::{Navigation, Token, TokenKind};
use plume_syntax::{LineIndex, TextRange, TextSize};
use proptest::prelude::*;

fn tokens(text: &str, range: Option<TextRange>) -> Vec<Token> {
    let m = model(text);
    let navigation = Navigation {
        model: &m,
        registry: &REGISTRY,
        path: None,
        workspace: None,
    };
    navigation.tokens(range)
}

fn check(text: &str, expected: &Expect) {
    let index = LineIndex::new(text);
    let lines: Vec<String> = tokens(text, None)
        .into_iter()
        .map(|t| {
            let at = index.line_col(t.range.start());
            let written = &text[usize::from(t.range.start())..usize::from(t.range.end())];
            let mut line = format!("{}:{} {written} {:?}", at.line, at.col, t.kind);
            for (bit, name) in [
                (Token::DEFINITION, "definition"),
                (Token::MODIFICATION, "modification"),
                (Token::DEFAULT_LIBRARY, "defaultLibrary"),
            ] {
                if t.modifiers & bit != 0 {
                    line.push(' ');
                    line.push_str(name);
                }
            }
            line
        })
        .collect();
    expected.assert_eq(&(lines.join("\n") + "\n"));
}

#[test]
fn variables_are_named_without_their_dollar_braces_or_index() {
    check(
        "proc p {x {y 1}} {\n    set a(b) $x\n    puts ${y}$a(b)\n    incr ::n::c\n}\nunknown_one $z \"#no\" {# data}\n",
        &expect![[r"
            0:0 proc Keyword
            0:5 p Function definition
            0:8 x Parameter definition
            0:11 y Parameter definition
            1:4 set Function defaultLibrary
            1:8 a Variable modification
            1:14 x Parameter
            2:4 puts Function defaultLibrary
            2:11 y Parameter
            2:14 a Variable
            3:4 incr Function defaultLibrary
            3:9 ::n:: Namespace
            3:14 c Variable modification
            5:13 z Variable
            5:22 # data Comment
        "]],
    );
}

#[test]
fn commands_are_named_by_what_they_resolve_to() {
    check(
        "namespace eval ns {\n    proc q {} {}\n}\nns::q\nstring length abc\nlsort -unique {}\nif {1} then {return} else {nothing}\n",
        &expect![[r"
            0:0 namespace Keyword
            0:10 eval Method defaultLibrary
            0:15 ns Namespace definition
            1:4 proc Keyword
            1:9 q Function definition
            3:0 ns:: Namespace
            3:4 q Function
            4:0 string Function defaultLibrary
            4:7 length Method defaultLibrary
            5:0 lsort Function defaultLibrary
            5:6 -unique Property
            6:0 if Keyword
            6:7 then Keyword
            6:13 return Keyword
            6:21 else Keyword
        "]],
    );
}

#[test]
fn classes_methods_and_objects() {
    check(
        "oo::class create A {}\noo::class create B {\n    superclass A\n    variable v\n    method m {p} {my m $p; set v [self]; my nope}\n}\nB create o\no m 1\no destroy\nset r [B new]\n$r m 2\n",
        &expect![[r"
            0:0 oo::class Keyword
            0:10 create Method defaultLibrary
            0:17 A Class definition
            1:0 oo::class Keyword
            1:10 create Method defaultLibrary
            1:17 B Class definition
            2:4 superclass Keyword
            2:15 A Class
            3:4 variable Keyword
            3:13 v Variable definition
            4:4 method Keyword
            4:11 m Method definition
            4:14 p Parameter definition
            4:18 my Function defaultLibrary
            4:21 m Method
            4:24 p Parameter
            4:27 set Function defaultLibrary
            4:31 v Variable modification
            4:34 self Function defaultLibrary
            4:41 my Function defaultLibrary
            6:0 B Class
            6:2 create Method defaultLibrary
            6:9 o Variable definition
            7:0 o Variable
            7:2 m Method
            8:0 o Variable
            8:2 destroy Method defaultLibrary
            9:0 set Function defaultLibrary
            9:4 r Variable modification
            9:7 B Class
            9:9 new Method defaultLibrary
            10:1 r Variable
            10:3 m Method
        "]],
    );
}

#[test]
fn comments_and_scripts_plume_guesses_at_or_never_runs() {
    check(
        "# one \\\n   two\nfoo_each x $c {\n    # inside\n    set y [string length $x]\n}\nif 0 {\n    # dead\n    puts $y\n}\nputs a#b ;# tail\n",
        &expect![[r"
            0:0 # one \ Comment
            1:3 two Comment
            2:12 c Variable
            3:4 # inside Comment
            4:4 set Function defaultLibrary
            4:8 y Variable modification
            4:11 string Function defaultLibrary
            4:18 length Method defaultLibrary
            4:26 x Variable
            6:0 if Keyword
            7:4 # dead Comment
            8:4 puts Function defaultLibrary
            8:10 y Variable
            10:0 puts Function defaultLibrary
            10:10 # tail Comment
        "]],
    );
}

#[test]
fn the_words_that_steer_or_make_names_are_keywords() {
    let kind = |command: &str| tokens(command, None).first().map(|t| t.kind);
    for command in [
        "if",
        "for",
        "foreach",
        "lmap",
        "while",
        "switch",
        "break",
        "continue",
        "return",
        "try",
        "throw",
        "error",
        "catch",
        "tailcall",
        "uplevel",
        "proc",
        "namespace",
        "variable",
        "global",
        "upvar",
        "oo::class",
        "oo::define",
        "oo::objdefine",
    ] {
        assert_eq!(kind(command), Some(TokenKind::Keyword), "{command}");
    }
    for command in ["set", "puts", "expr", "string", "list"] {
        assert_eq!(kind(command), Some(TokenKind::Function), "{command}");
    }
}

#[test]
fn a_range_gives_the_tokens_that_touch_it() {
    let text = "set a 1\nset b 2\nset c 3\n";
    let line = TextRange::new(TextSize::new(8), TextSize::new(15));
    let inside = tokens(text, Some(line));
    let all = tokens(text, None);
    assert_eq!(inside, all[2..4]);
}

proptest! {
    #[test]
    fn tokens_are_sorted_and_do_not_overlap(
        text in "([a-z]{1,3}|proc |set |if |my |oo::class create |[ {}\\[\\]$\";#:()\\\\\né]){0,40}"
    ) {
        let mut end = 0;
        for t in tokens(&text, None) {
            let (from, to) = (usize::from(t.range.start()), usize::from(t.range.end()));
            prop_assert!(from >= end && from < to, "{t:?}");
            prop_assert!(!text[from..to].contains('\n'), "{t:?}");
            end = to;
        }
    }
}
