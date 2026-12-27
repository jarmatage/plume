//! Names that one slip of the keyboard tells apart, for the findings that
//! say "did you mean". `plume_config::suggest` allows more differences: it
//! is only asked about a name that is certainly wrong.

/// The one slip that makes the written name of the meant one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slip {
    /// Another character in its place: the written one, then the meant one.
    Replaced(char, char),
    /// A character too many.
    Added(char),
    /// A character left out.
    Dropped(char),
    /// Two neighbours in the wrong order.
    Swapped(char, char),
}

impl Slip {
    /// Whether only letters are involved: names that differ by a digit or an
    /// underscore are often two names.
    pub(super) fn of_letters(self) -> bool {
        match self {
            Slip::Added(c) | Slip::Dropped(c) => c.is_alphabetic(),
            Slip::Replaced(a, b) | Slip::Swapped(a, b) => a.is_alphabetic() && b.is_alphabetic(),
        }
    }
}

/// The one insertion, deletion, substitution or swap of neighbours (an
/// optimal string alignment distance of 1) between `written` and `meant`,
/// which start with the same character.
pub(super) fn slip(written: &str, meant: &str) -> Option<Slip> {
    let mut w = written.chars();
    let mut m = meant.chars();
    let mut same = 0;
    // The first characters that differ.
    let (a, b) = loop {
        match (w.next(), m.next()) {
            (Some(a), Some(b)) if a == b => same += 1,
            (None, None) => return None,
            differ => break differ,
        }
    };
    if same == 0 {
        return None;
    }
    let (after_w, after_m) = (w.as_str(), m.as_str());
    match (a, b) {
        (Some(a), None) => after_w.is_empty().then_some(Slip::Added(a)),
        (None, Some(b)) => after_m.is_empty().then_some(Slip::Dropped(b)),
        (Some(a), Some(b)) => {
            if after_w == after_m {
                Some(Slip::Replaced(a, b))
            } else if after_w.strip_prefix(b) == Some(after_m) {
                Some(Slip::Added(a))
            } else if after_m.strip_prefix(a) == Some(after_w) {
                Some(Slip::Dropped(b))
            } else {
                let swapped = after_w.strip_prefix(b).zip(after_m.strip_prefix(a));
                swapped
                    .is_some_and(|(w, m)| w == m)
                    .then_some(Slip::Swapped(a, b))
            }
        }
        (None, None) => None,
    }
}

/// Whether both names end with the same character. A name with another end
/// is often a name of its own: `rows` and `row`, `clka` and `clkb`, `putsx`.
pub(super) fn ends_alike(a: &str, b: &str) -> bool {
    a.chars().next_back() == b.chars().next_back()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_slip() {
        for (written, meant, expected) in [
            ("braek", "break", Some(Slip::Swapped('a', 'e'))),
            ("brek", "break", Some(Slip::Dropped('a'))),
            ("breeak", "break", Some(Slip::Added('e'))),
            ("bresk", "break", Some(Slip::Replaced('s', 'a'))),
            ("brea", "break", Some(Slip::Dropped('k'))),
            ("breakk", "break", Some(Slip::Added('k'))),
            ("breka", "break", Some(Slip::Swapped('k', 'a'))),
            ("pt", "put", Some(Slip::Dropped('u'))),
            ("sét", "set", Some(Slip::Replaced('é', 'e'))),
            // The same name, two slips, or another first character.
            ("break", "break", None),
            ("berak", "bresk", None),
            ("bk", "break", None),
            ("breaker", "break", None),
            ("rbeak", "break", None),
            ("reak", "break", None),
            ("abreak", "break", None),
            ("map", "lmap", None),
            ("", "", None),
            ("", "a", None),
        ] {
            assert_eq!(slip(written, meant), expected, "{written} {meant}");
        }
    }
}
