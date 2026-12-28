//! The names of the procs that the workspace's own files define, read from
//! their texts: every build reads those, whichever files it summarizes, so
//! what a rule says of a name is the same in all of them. Each root has its
//! own, for the same reason: which other projects a run covers says nothing of
//! this one.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::names::tail;

/// The words before the name of a command that is made otherwise than by a
/// `proc` that starts a command, and how many names come after each: `list proc
/// NAME`, `my_proc NAME`, `interp alias {} NAME`, `oo::class create NAME`,
/// `rename OLD NAME`.
const MAKERS: [(&str, usize); 4] = [("proc", 1), ("alias", 1), ("create", 1), ("rename", 2)];

/// A command that a text defines.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ProcName {
    /// As it is written, without a leading `::`.
    name: String,
    /// It is a proc that a call from the global namespace reaches by that name.
    /// A relative name after a `namespace eval` may be in any namespace.
    global: bool,
}

/// The names of each file, and those of each root together.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProcNames {
    files: HashMap<PathBuf, Vec<ProcName>>,
    roots: Vec<(PathBuf, Arc<ProjectProcs>)>,
}

/// The names of the files below a root, each with the number of files that
/// define it.
#[derive(Debug, Clone, Default)]
pub(crate) struct ProjectProcs {
    global: HashMap<String, usize>,
    /// The last parts of all names.
    tails: HashMap<String, usize>,
}

impl ProcNames {
    /// No names yet, of the files below these `roots`.
    pub(crate) fn below(roots: &[PathBuf]) -> ProcNames {
        ProcNames {
            files: HashMap::new(),
            roots: roots
                .iter()
                .map(|root| (root.clone(), Arc::default()))
                .collect(),
        }
    }

    /// Takes the names of the file at `path` from its `text`, in place of those
    /// it had. Whether a name came or went for some root.
    pub(crate) fn note(&mut self, path: &Path, text: &str) -> bool {
        let new = names_in(text);
        let old = self.files.get(path).map_or(&[][..], Vec::as_slice);
        if old == new {
            return false;
        }
        let mut moved = false;
        // A file of a nested project is one of the outer project too.
        for (_, all) in self
            .roots
            .iter_mut()
            .filter(|(root, _)| path.starts_with(root))
        {
            let all = Arc::make_mut(all);
            // First the new ones: a name that stays neither comes nor goes.
            for name in &new {
                moved |= all.add(name);
            }
            for name in old {
                moved |= all.remove(name);
            }
        }
        self.files.insert(path.to_owned(), new);
        moved
    }

    /// The names that the project of the file at `path` has: those below the
    /// innermost root that holds it.
    pub(crate) fn around(&self, path: &Path) -> Arc<ProjectProcs> {
        self.roots
            .iter()
            .filter(|(root, _)| path.starts_with(root))
            .max_by_key(|(root, _)| root.components().count())
            .map_or_else(Arc::default, |(_, all)| Arc::clone(all))
    }
}

impl ProjectProcs {
    /// Whether a file defines a proc that a call of `name` from the global
    /// namespace would run.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.global.contains_key(name.trim_start_matches(':'))
    }

    /// Whether a file may define a command whose name ends in `tail`, whatever
    /// its namespace.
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

/// The commands that `text` defines, sorted and each once: the procs whose
/// `proc` starts a command and whose name is written plainly, and whatever else
/// one of [`MAKERS`] may make.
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
        .chain(made_in(text))
        .collect();
    // A name that is global comes first, and is the one that stays.
    names.sort_unstable_by(|a, b| (&a.name, b.global).cmp(&(&b.name, a.global)));
    names.dedup_by(|a, b| a.name == b.name);
    names
}

/// The names after the [`MAKERS`] of `text`, braced and quoted ones too. A text
/// that only looks like one of them, as in a comment, does no harm: its name is
/// then not taken for a slip.
fn made_in(text: &str) -> impl Iterator<Item = ProcName> {
    MAKERS.iter().flat_map(move |&(maker, count)| {
        text.match_indices(maker).flat_map(move |(at, _)| {
            let rest = &text[at + maker.len()..];
            let line = rest.lines().next().unwrap_or_default();
            line.starts_with([' ', '\t'])
                .then(|| {
                    line.split([' ', '\t', '{', '}', '"', ';', '[', ']'])
                        .map(|word| word.trim_start_matches(':'))
                        .filter(|word| !tail(word).is_empty() && !word.contains(['$', '\\']))
                        .take(count)
                })
                .into_iter()
                .flatten()
                .map(|name| ProcName {
                    name: name.to_owned(),
                    global: false,
                })
        })
    })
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
            (
                "# proc a {} {}\nputs proc b\n#proc c {} {}\n",
                &["?a", "?b", "?c"],
            ),
            ("procs a b\nproc\nproc :: {} {}\n", &["?a"][..0]),
            ("puts \\\n proc a b\n", &["?a"]),
            // A name that is computed.
            ("proc $n\nproc a\\\n", &[]),
        ] {
            assert_eq!(names(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_command_made_otherwise_has_a_name_too() {
        for (text, expected) in [
            (
                "proc {a} {} {}\nproc \"n::b\" {} {}\n",
                &["?a", "?n::b"][..],
            ),
            (
                "uplevel #0 [list proc a {} {}]\nmy_proc ::b {} {}\n",
                &["?a", "?b"],
            ),
            (
                "interp alias {} a {} puts\ninterp alias $i b {} puts\n",
                &["?a", "?b"],
            ),
            ("oo::class create a {method m {} {}}\n", &["?a"]),
            ("rename a {}\nrename b n::c\n", &["?a", "?b", "?n::c"]),
            // The proc, not the comment.
            ("# proc a is one\nproc a {} {}\n", &["a"]),
            ("create_clock x\nproc p {} {a}\n", &["p"]),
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
        let mut names = ProcNames::below(&[PathBuf::from("/")]);
        let (one, two) = (Path::new("/one"), Path::new("/two"));
        assert!(names.note(one, "proc n::a {} {}\n"));
        let all = names.around(one);
        assert!(all.has("::n::a") && all.has_tail("a") && !all.has("a"));
        assert!(!names.note(two, "proc n::a {x} {}\n"));
        assert!(!names.note(one, ""));
        assert!(!names.note(two, "# more\nproc n::a {x} {}\n"));
        assert!(names.note(two, "proc n::a {} {}\nproc b {} {}\n"));
        assert!(names.note(two, "proc b {} {}\n"));
        let all = names.around(one);
        assert!(!all.has("n::a") && !all.has_tail("a") && all.has("b"));
    }

    #[test]
    fn a_project_has_the_names_below_its_root() {
        let mut names = ProcNames::below(&["/w", "/w/in", "/v"].map(PathBuf::from));
        assert!(names.note(Path::new("/w/a.tcl"), "proc a {} {}\n"));
        assert!(names.note(Path::new("/w/in/b.tcl"), "proc b {} {}\n"));
        assert!(!names.note(Path::new("/x/c.tcl"), "proc c {} {}\n"));
        let has = |path: &str| ["a", "b", "c"].map(|name| names.around(Path::new(path)).has(name));
        assert_eq!(has("/w/other.tcl"), [true, true, false]);
        assert_eq!(has("/w/in/other.tcl"), [false, true, false]);
        assert_eq!(has("/v/other.tcl"), [false; 3]);
        assert_eq!(has("/x/c.tcl"), [false; 3]);
    }
}
