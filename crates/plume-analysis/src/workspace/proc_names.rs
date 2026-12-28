//! The names of the procs that the workspace's own files define, read from
//! their texts: every build reads those, whichever files it summarizes, so
//! what a rule says of a name is the same in all of them.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::names::tail;

/// A proc that a text defines.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ProcName {
    /// As it is written, without a leading `::`.
    name: String,
    /// A call from the global namespace reaches the proc by that name. A
    /// relative name after a `namespace eval` may be in any namespace.
    global: bool,
}

/// The names of each file.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProcNames {
    files: HashMap<PathBuf, Vec<ProcName>>,
    all: Arc<ProjectProcs>,
}

/// The names of all files, each with the number of files that define it.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProjectProcs {
    global: HashMap<String, usize>,
    /// The last parts of the names, of those that aren't global too.
    tails: HashMap<String, usize>,
}

impl ProcNames {
    /// Takes the names of the file at `path` from its `text`, in place of those
    /// it had. Whether a name came or went for the whole workspace.
    pub(crate) fn note(&mut self, path: &Path, text: &str) -> bool {
        let new = names_in(text);
        let old = self.files.get(path).map_or(&[][..], Vec::as_slice);
        if old == new {
            return false;
        }
        let all = Arc::make_mut(&mut self.all);
        // First the new ones: a name that stays neither comes nor goes.
        let mut moved = false;
        for name in &new {
            moved |= all.add(name);
        }
        for name in old {
            moved |= all.remove(name);
        }
        self.files.insert(path.to_owned(), new);
        moved
    }

    /// The names of all files.
    pub(crate) fn all(&self) -> &Arc<ProjectProcs> {
        &self.all
    }
}

impl ProjectProcs {
    /// Whether a file defines a proc that a call of `name` from the global
    /// namespace would run.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.global.contains_key(name.trim_start_matches(':'))
    }

    /// Whether a file defines a proc whose name ends in `tail`, whatever its
    /// namespace.
    pub(crate) fn has_tail(&self, tail: &str) -> bool {
        self.tails.contains_key(tail)
    }

    /// Whether the name is new.
    fn add(&mut self, proc: &ProcName) -> bool {
        let mut new = count(&mut self.tails, tail(&proc.name));
        if proc.global {
            new |= count(&mut self.global, &proc.name);
        }
        new
    }

    /// Whether no other file has the name.
    fn remove(&mut self, proc: &ProcName) -> bool {
        let mut gone = uncount(&mut self.tails, tail(&proc.name));
        if proc.global {
            gone |= uncount(&mut self.global, &proc.name);
        }
        gone
    }
}

fn count(counts: &mut HashMap<String, usize>, name: &str) -> bool {
    if let Some(count) = counts.get_mut(name) {
        *count += 1;
        return false;
    }
    counts.insert(name.to_owned(), 1);
    true
}

fn uncount(counts: &mut HashMap<String, usize>, name: &str) -> bool {
    match counts.get_mut(name) {
        Some(count) if *count > 1 => {
            *count -= 1;
            false
        }
        _ => counts.remove(name).is_some(),
    }
}

/// The procs that `text` defines, sorted and without repeats: each `proc` that
/// starts a command, but for those with a computed or quoted name.
fn names_in(text: &str) -> Vec<ProcName> {
    let first_eval = OnceCell::new();
    let mut names: Vec<ProcName> = text
        .match_indices("proc")
        .filter(|&(at, _)| starts_command(&text[..at]))
        .filter_map(|(at, word)| {
            let name = name_after(&text[at + word.len()..])?;
            let global = name.starts_with("::")
                || first_eval
                    .get_or_init(|| namespace_eval(text))
                    .is_none_or(|eval| at < eval);
            Some(ProcName {
                name: name.trim_start_matches(':').to_owned(),
                global,
            })
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Whether a word that comes after `before` is the first of a command: on its
/// line there is nothing before it but blanks or what ends a command or opens a
/// script. A comment has its `#` there.
fn starts_command(before: &str) -> bool {
    let before = before.strip_suffix("::").unwrap_or(before);
    let before = before.trim_end_matches([' ', '\t', '\u{feff}']);
    match before.strip_suffix(['\n', '\r']) {
        Some(line) => !line.trim_end_matches('\r').ends_with('\\'),
        None => before.is_empty() || before.ends_with([';', '{', '[']),
    }
}

/// The name in `rest`, the text after a `proc`; `None` for one that is computed
/// or quoted, and where no word follows it.
fn name_after(rest: &str) -> Option<&str> {
    let start = rest.trim_start_matches([' ', '\t']);
    let end = start.find(char::is_whitespace)?;
    let name = &start[..end];
    let plain = !name.contains(['$', '[', ']', '\\', '"', '{', '}', ';']);
    let defined = start.len() < rest.len()
        && plain
        && !tail(name).is_empty()
        && start[end..].starts_with([' ', '\t']);
    defined.then_some(name)
}

/// Where the first `namespace eval` of `text` is.
fn namespace_eval(text: &str) -> Option<usize> {
    text.match_indices("namespace")
        .find(|(at, word)| {
            let rest = &text[at + word.len()..];
            let argument = rest.trim_start_matches([' ', '\t']);
            argument.len() < rest.len() && argument.starts_with("ev")
        })
        .map(|(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names in `text`, one that isn't global with a `?` before it.
    fn names(text: &str) -> Vec<String> {
        names_in(text)
            .into_iter()
            .map(|proc| format!("{}{}", if proc.global { "" } else { "?" }, proc.name))
            .collect()
    }

    #[test]
    fn a_proc_that_starts_a_command_has_its_name_read() {
        for (text, expected) in [
            ("proc a {} {}\n", &["a"][..]),
            ("\u{feff}proc a {} {}\r\nproc b {} {}\r\n", &["a", "b"]),
            ("  ::proc\t::a::b {x} {}", &["a::b"]),
            ("if {$x} {proc a {} {}}; proc b {} {}", &["a", "b"]),
            ("proc a \\\n  {x} {}\n", &["a"]),
            ("proc a {} {}\nproc a {x} {}\n", &["a"]),
            // Not a command, or one that is commented out.
            ("# proc a {} {}\nputs proc a\n#proc b {} {}\n", &[]),
            ("my_proc a {} {}\nprocs a b\nproc\nproc a\n", &[]),
            ("puts \\\n proc a b\n", &[]),
            // A name that plume can't read.
            ("proc $n {} {}\nproc a[x] {} {}\nproc a\\ b {} {}\n", &[]),
            ("proc {a b} {} {}\nproc \"a\" {} {}\nproc :: {} {}\n", &[]),
        ] {
            assert_eq!(names(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_relative_name_after_a_namespace_eval_is_in_any_namespace() {
        let text = "proc a {} {}\nnamespace  eval n {\nproc b {} {}\n}\nproc ::n::c {} {}\n";
        assert_eq!(names(text), ["a", "?b", "n::c"]);
        assert_eq!(names("namespace export a\nproc a {} {}\n"), ["a"]);
    }

    #[test]
    fn a_name_comes_with_its_first_file_and_goes_with_its_last() {
        let mut names = ProcNames::default();
        let (one, two) = (Path::new("/one"), Path::new("/two"));
        assert!(names.note(one, "proc n::a {} {}\n"));
        assert!(names.all().has("::n::a") && names.all().has_tail("a") && !names.all().has("a"));
        assert!(!names.note(two, "proc n::a {x} {}\n"));
        assert!(!names.note(one, ""));
        assert!(!names.note(two, "# more\nproc n::a {x} {}\n"));
        assert!(names.note(two, "proc n::a {} {}\nproc b {} {}\n"));
        assert!(names.note(two, "proc b {} {}\n"));
        assert!(!names.all().has("n::a") && !names.all().has_tail("a") && names.all().has("b"));
    }
}
