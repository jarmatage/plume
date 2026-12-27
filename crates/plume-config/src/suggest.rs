//! "Did you mean" suggestions for misspelled keys and rule names.

/// The candidate closest to `word` by Levenshtein distance, when that
/// distance is at most `max(2, len / 3)` (`len` in chars). Ties go to the
/// first candidate.
pub fn suggest<'a>(word: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let limit = (word.chars().count() / 3).max(2);
    let mut best: Option<(usize, &str)> = None;
    for candidate in candidates {
        let d = levenshtein(word, candidate);
        if d <= limit && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, candidate));
        }
    }
    best.map(|(_, c)| c)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if ca == *cb {
                diagonal
            } else {
                1 + diagonal.min(above).min(row[j])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances() {
        assert_eq!(levenshtein("", "abc"), 3);
        assert_eq!(levenshtein("kitten", "sitting"), 3);
        assert_eq!(levenshtein("line-lenght", "line-length"), 2);
    }

    #[test]
    fn suggestions() {
        let keys = ["line-length", "exclude", "extensions"];
        assert_eq!(suggest("line-lenght", keys), Some("line-length"));
        assert_eq!(suggest("exclud", keys), Some("exclude"));
        assert_eq!(suggest("bogus", keys), None);
        // Ties go to the first candidate.
        assert_eq!(suggest("ab", ["aa", "bb"]), Some("aa"));
    }
}
