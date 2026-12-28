//! Which workspace files can add to the file graph, judged by their text, so
//! that a build can put off summarizing the others until a checked file turns
//! out to see them.

use plume_signatures::Registry;

use crate::names::tail;

/// One of these is in every command a summary reads a link from: `source`,
/// `package require`, `provide` and `ifneeded`, the writes of `auto_path`,
/// and `tcl::tm::path add`.
const WORDS: [&str; 4] = ["source", "package", "auto_path", "tm::path"];

/// Whether the summary of a file with this text may have a `source`, a
/// `package` fact or an `auto_path` addition
/// (`FileSummary::links`): its text holds one of the words those commands
/// need, or an escape that can spell a letter of one.
///
/// A word with a `-` right before it doesn't count: it is part of a longer
/// word, as in SDC's `create_generated_clock -source`.
///
/// `false` is a promise; `true` is not. The test looks no further at where in
/// the text a word or an escape stands, so it also holds for a script that is
/// decoded twice (`ifneeded foo 1.0 "so\\urce a.tcl"`).
#[must_use]
pub fn may_link(text: &str) -> bool {
    // No escape ends in `-` but `\-`, which is a `-` itself.
    WORDS.iter().any(|word| {
        text.match_indices(word)
            .any(|(at, _)| !text[..at].ends_with('-'))
    }) || text
        .as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'\\' && may_spell(pair[1]))
}

/// Whether a file with this text may give a bundled command another meaning
/// (`FileSummary::redefines`): the word `proc` is before a name with the tail
/// of one and the text names its namespace, or the text has the words of a `rename`, an `interp alias` or a
/// `namespace import`. As with [`may_link`], `false` is a promise: a text that
/// spells `proc` with an escape may link.
pub(crate) fn may_redefine(text: &str, registry: &Registry) -> bool {
    let proc = text.match_indices("proc").any(|(at, word)| {
        let rest = &text[at + word.len()..];
        let name = rest.trim_start_matches(|c: char| {
            c.is_ascii_whitespace() || matches!(c, '\\' | '{' | '"' | ':')
        });
        let end = name
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '\\' | '{' | '}' | '"' | ';'))
            .unwrap_or(name.len());
        name.len() < rest.len() && may_be_bundled(text, registry, tail(&name[..end]))
    });
    proc || has_word(text, "rename")
        || (has_word(text, "alias") && text.contains("interp"))
        || (has_word(text, "import") && text.contains("namespace"))
        // The letters of those words that `may_spell` doesn't have.
        || text.contains("\\l")
        || text.contains("\\i")
}

/// Whether a proc that `text` calls `tail`, in whatever namespace, may have the
/// name of a bundled command: the text has each part of that one's namespace.
fn may_be_bundled(text: &str, registry: &Registry, tail: &str) -> bool {
    registry
        .bundled_namespaces(tail)
        .iter()
        .any(|namespace| namespace.split("::").all(|part| text.contains(part)))
}

/// Whether `text` has `word` with no letter, digit or `_` beside it.
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    text.match_indices(word).any(|(at, _)| {
        !part(text[..at].chars().next_back()) && !part(text[at + word.len()..].chars().next())
    })
}

/// Whether a backslash before `next` can read as a character of [`WORDS`]:
/// a hex, Unicode or octal escape, or the character itself. `\a`, `\r` and
/// `\t` read as control characters, and `\u` is the Unicode escape.
fn may_spell(next: u8) -> bool {
    matches!(next, b'x' | b'u' | b'U' | b'0'..=b'7') || b"socepkg_hm:".contains(&next)
}
