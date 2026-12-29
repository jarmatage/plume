//! Property tests: the parser is lossless and never panics on any input.

mod common;

use plume_syntax::{
    NullClassifier, SyntaxKind, parse, raw_word_literal, source_text, split_list, word_shape,
};
use proptest::prelude::*;

proptest! {
    /// Arbitrary source (see [`common::TCL_SOURCE`]) parses losslessly and
    /// without panicking.
    #[test]
    fn lossless_and_no_panic(s in common::TCL_SOURCE) {
        prop_assert_eq!(parse(&s, &NullClassifier).syntax_node().to_string(), s);
    }

    /// Splitting arbitrary text as a list never panics.
    #[test]
    fn split_list_no_panic(s in common::TCL_SOURCE) {
        let _ = split_list(&s);
    }
}

const SNIPPETS: &[&str] = &[
    "proc p {a {b 1}} {",
    "}",
    "if {",
    "} {",
    "} else {",
    "expr {",
    "$x",
    "[",
    "]",
    "\"",
    "{",
    "{*}",
    "\\",
    "\n",
    " ",
    ";",
    "#",
    "(",
    ")",
    "foreach {a b} $l {",
    "while {",
    "1 + ",
    "eq",
    "?",
    ":",
    "${",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    /// Structured snippets parse losslessly under a classifier that makes
    /// bodies, conditions and parameter lists re-parse.
    #[test]
    fn classified_lossless_and_no_panic(
        parts in prop::collection::vec(prop::sample::select(SNIPPETS), 0..60)
    ) {
        let s = parts.join("");
        prop_assert_eq!(
            parse(&s, &common::TestClassifier).syntax_node().to_string(),
            s
        );
    }
    /// The text and the literal read from the tree are those of the source,
    /// also where a braced word was re-parsed; a word that is only text holds
    /// no node.
    #[test]
    fn words_of_the_tree_are_those_of_the_source(
        parts in prop::collection::vec(prop::sample::select(SNIPPETS), 0..60)
    ) {
        let s = parts.join("");
        for node in parse(&s, &common::TestClassifier).syntax_node().descendants() {
            let text = &s[node.text_range()];
            prop_assert_eq!(source_text(&node), text);
            if !matches!(
                node.kind(),
                SyntaxKind::BARE_WORD | SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
            ) {
                continue;
            }
            let shape = word_shape(&node);
            let literal = if shape.expanded { None } else { raw_word_literal(text) };
            prop_assert_eq!(&shape.literal, &literal, "{}", text);
            prop_assert!(!shape.has_no_parts() || node.first_child().is_none(), "{}", text);
        }
    }
}
