//! Property tests: the parser is lossless and never panics on any input.

mod common;

use plume_syntax::{NullClassifier, parse, split_list};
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
}
