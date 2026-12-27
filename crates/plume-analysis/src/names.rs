//! Helpers for Tcl names: namespaces, variables and identifiers.

/// The fully qualified form of `name` written inside `namespace`: a name that
/// starts with `::` stays as it is.
///
/// ```
/// # use plume_analysis::qualify;
/// assert_eq!(qualify("::a", "::b"), "::b");
/// assert_eq!(qualify("::", "b"), "::b");
/// assert_eq!(qualify("::a", "b::c"), "::a::b::c");
/// ```
#[must_use]
pub fn qualify(namespace: &str, name: &str) -> String {
    if name.starts_with("::") {
        name.to_owned()
    } else if namespace.ends_with("::") {
        format!("{namespace}{name}")
    } else {
        format!("{namespace}::{name}")
    }
}

/// The namespace part of a qualified name: `::a::b` gives `::a`, and `::b`
/// gives `::`. A name without `::` is in the global namespace.
#[must_use]
pub fn namespace_of(qualified: &str) -> String {
    match qualified.rfind("::") {
        Some(0) | None => "::".to_owned(),
        Some(i) => qualified[..i].to_owned(),
    }
}

/// The last `::`-separated part of a name.
///
/// ```
/// # use plume_analysis::tail;
/// assert_eq!(tail("::a::b"), "b");
/// assert_eq!(tail("b"), "b");
/// assert_eq!(tail("::a::"), "");
/// ```
#[must_use]
pub fn tail(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// The base name of a variable word and whether it names an array element:
/// `a(x)` gives `("a", true)`. `None` when the name contains `::` (a
/// namespace variable) or its base name is empty (`""`, `(x)`).
#[must_use]
pub fn var_name_parts(literal: &str) -> Option<(String, bool)> {
    let (base, element) = array_parts(literal);
    if base.is_empty() || base.contains("::") {
        return None;
    }
    Some((base.to_owned(), element))
}

/// [`var_name_parts`] of a name that starts with `::`, which it keeps.
pub(crate) fn qualified_name_parts(literal: &str) -> Option<(String, bool)> {
    let (base, element) = array_parts(literal);
    let named = base.strip_prefix("::").is_some_and(|name| !name.is_empty());
    named.then(|| (base.to_owned(), element))
}

/// A variable name without its index, and whether it has one. Tcl reads
/// `name(index)` only when the last char is `)`.
fn array_parts(literal: &str) -> (&str, bool) {
    match literal.find('(') {
        Some(open) if literal.ends_with(')') => (&literal[..open], true),
        _ => (literal, false),
    }
}

/// Whether `s` matches `^[A-Za-z_][A-Za-z0-9_]*$`.
#[must_use]
pub fn is_identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Tcl's `string match`: `*`, `?`, `[chars]` with ranges, and `\` quoting
/// the next character.
pub(crate) fn string_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut at, mut read) = (0, 0);
    // The last `*`: the pattern after it, and the text it has taken. Every
    // other element takes one character, so only the last `*` ever has to
    // take more, and a match takes no more than pattern times text steps.
    let mut star = None;
    loop {
        if pattern.get(at) == Some(&'*') {
            at += 1;
            star = Some((at, read));
            continue;
        }
        match text.get(read) {
            Some(&c) => {
                if let Some(next) = element_takes(&pattern, at, c) {
                    (at, read) = (next, read + 1);
                    continue;
                }
            }
            None if at == pattern.len() => return true,
            None => {}
        }
        match star {
            Some((after, taken)) if taken < text.len() => {
                (at, read) = (after, taken + 1);
                star = Some((after, taken + 1));
            }
            _ => return false,
        }
    }
}

/// Where the pattern goes on when its element at `at`, one that is no `*`,
/// takes `c`.
fn element_takes(pattern: &[char], at: usize, c: char) -> Option<usize> {
    match *pattern.get(at)? {
        '?' => Some(at + 1),
        '[' => {
            let mut at = at + 1;
            let mut hit = false;
            while let Some(&low) = pattern.get(at).filter(|&&low| low != ']') {
                match (pattern.get(at + 1), pattern.get(at + 2)) {
                    (Some('-'), Some(&high)) if high != ']' => {
                        hit |= (low.min(high)..=low.max(high)).contains(&c);
                        at += 3;
                    }
                    _ => {
                        hit |= low == c;
                        at += 1;
                    }
                }
            }
            // A set that never closes ends the pattern.
            hit.then(|| pattern.len().min(at + 1))
        }
        '\\' => match pattern.get(at + 1) {
            Some(&quoted) => (quoted == c).then_some(at + 2),
            None => (c == '\\').then_some(at + 1),
        },
        p => (p == c).then_some(at + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::string_match;

    /// Each row is what `string match` of tclsh 8.6 says.
    #[test]
    fn string_match_is_tcls() {
        for (pattern, text, matched) in [
            ("a*b*c", "aXbYc", true),
            ("a*b*c", "aXbY", false),
            ("*ab", "aaab", true),
            ("*a*a*b", "aaaa", false),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("[a-c]*", "b1", true),
            ("[c-a]x", "bx", true),
            ("a[bc", "ab", true),
            ("a[bc", "abd", false),
            (r"\*x", "*x", true),
            (r"\*x", "ax", false),
            (r"a\", r"a\", true),
            ("*[0-9]", "ab7", true),
            ("*", "", true),
            ("?*", "", false),
        ] {
            assert_eq!(string_match(pattern, text), matched, "{pattern:?} {text:?}");
        }
    }

    /// Trying every split for every `*` would take longer than the test
    /// run.
    #[test]
    fn many_stars_do_not_backtrack_into_each_other() {
        let pattern = "*a".repeat(30) + "*b";
        assert!(!string_match(&pattern, &"a".repeat(2_000)));
    }
}
