//! The helpers over the tree: `command_words`, `word_shape`, `split_list`
//! and the raw-kind conversion.

use plume_syntax::{
    ListError, NullClassifier, SyntaxKind, command_words, parse, read_list, split_list, word_shape,
};

#[test]
fn command_words_and_shapes() {
    let root = parse("set {a b} \"c\" {*}$d e", &NullClassifier).syntax_node();
    let command = root
        .descendants()
        .find(|n| n.kind() == SyntaxKind::COMMAND)
        .expect("a command");
    let words = command_words(&command);
    assert_eq!(words.len(), 5);
    let shapes: Vec<(Option<String>, bool, bool)> = words
        .iter()
        .map(|w| {
            let s = word_shape(w);
            (s.literal, s.braced, s.expanded)
        })
        .collect();
    let expected = [
        (Some("set"), false, false),
        (Some("a b"), true, false),
        (Some("c"), false, false),
        (None, false, true),
        (Some("e"), false, false),
    ];
    let expected: Vec<(Option<String>, bool, bool)> = expected
        .into_iter()
        .map(|(l, b, e)| (l.map(String::from), b, e))
        .collect();
    assert_eq!(shapes, expected);
}

#[test]
fn command_words_skip_non_word_children() {
    let root = parse("a [b c] ;d\n", &NullClassifier).syntax_node();
    let first = root
        .descendants()
        .find(|n| n.kind() == SyntaxKind::COMMAND)
        .expect("a command");
    assert_eq!(command_words(&first).len(), 2);
}

#[track_caller]
fn list(text: &str, expected: Option<&[&str]>) {
    let expected = expected.map(|e| e.iter().map(ToString::to_string).collect::<Vec<_>>());
    assert_eq!(split_list(text), expected, "list: {text:?}");
}

/// Every row checked against tclsh 8.6.14 (`llength` / `lindex`).
#[test]
fn split_list_table() {
    list("a b  c", Some(&["a", "b", "c"]));
    list("{a b} c", Some(&["a b", "c"]));
    list("\"a b\" c", Some(&["a b", "c"]));
    list("a\\ b", Some(&["a b"]));
    list("{x {y 1}}", Some(&["x {y 1}"]));
    list("\n a \t", Some(&["a"]));
    list("", Some(&[]));
    list("{a", None);
    list("{a}b", None);
    list("\"a\"b", None);
}

/// What is wrong with a malformed list, by the message of tclsh 8.6.14.
#[test]
fn read_list_errors() {
    for (text, error) in [
        ("a {b", ListError::OpenBrace),
        ("{a\\}", ListError::OpenBrace),
        ("a \"b", ListError::OpenQuote),
        ("{a}b c", ListError::AfterBrace("b".to_owned())),
        ("\"a\"b c", ListError::AfterQuote("b".to_owned())),
    ] {
        assert_eq!(read_list(text), Err(error), "list: {text:?}");
    }
    assert_eq!(
        read_list("a {b c}"),
        Ok(vec!["a".to_owned(), "b c".to_owned()])
    );
}

/// More rows, also checked against tclsh 8.6.14.
#[test]
fn split_list_edge_cases() {
    list("\"a", None);
    list("\"a\\\"", None);
    list("{a}\\ b", None);
    list("a\u{b}b\u{c}c\rd", Some(&["a", "b", "c", "d"]));
    list("{a}\n{b}", Some(&["a", "b"]));
    list("{a\\}b}", Some(&["a\\}b"]));
    list("a{b c}", Some(&["a{b", "c}"]));
    list("\"a\\x41\"", Some(&["aA"]));
    list("{} \"\"", Some(&["", ""]));
    list("a\"b", Some(&["a\"b"]));
    list("{a} ", Some(&["a"]));
    list("a\\", Some(&["a\\"]));
    // A backslash-newline continues a bare element as one space ...
    list("a\\\n  b c", Some(&["a b", "c"]));
    // ... but a braced element keeps its interior verbatim.
    list("{a\\\n  b}", Some(&["a\\\n  b"]));
    list("é {😀 x}", Some(&["é", "😀 x"]));
}

#[test]
fn kind_from_raw_round_trips() {
    use plume_syntax::TclLanguage;
    use rowan::Language;

    let last = SyntaxKind::__LAST as u16;
    assert_eq!(last, 39, "a kind was added or removed: check its tests");
    for raw in 0..last {
        let kind = TclLanguage::kind_from_raw(rowan::SyntaxKind(raw));
        assert_eq!(kind as u16, raw, "{kind:?} is out of declaration order");
        assert_eq!(TclLanguage::kind_to_raw(kind), rowan::SyntaxKind(raw));
    }
    // The first token, the first node and the last node, by name.
    let kind = |raw| TclLanguage::kind_from_raw(rowan::SyntaxKind(raw));
    assert_eq!(kind(0), SyntaxKind::WHITESPACE);
    assert_eq!(kind(23), SyntaxKind::SCRIPT);
    assert_eq!(kind(last - 1), SyntaxKind::ARM_LIST);
}

#[test]
#[should_panic(expected = "assertion failed")]
fn kind_from_raw_rejects_last() {
    use plume_syntax::TclLanguage;
    use rowan::Language;

    let _ = TclLanguage::kind_from_raw(rowan::SyntaxKind(SyntaxKind::__LAST as u16));
}
