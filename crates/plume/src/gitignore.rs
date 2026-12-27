//! What the `.gitignore` files of a repository ignore.
//!
//! Only `.gitignore` files count, from the repository's top (the nearest
//! directory with a `.git`) down to the entry, a deeper file winning. The
//! user's global excludes and `.git/info/exclude` don't: they would make CI
//! and a developer's machine disagree. git's index isn't read, so a tracked
//! file that a pattern matches is ignored too.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// The `.gitignore` files read so far.
#[derive(Debug, Default)]
pub struct Gitignores {
    /// By directory, the matcher of its `.gitignore`; `None` without one.
    files: HashMap<PathBuf, Option<Rc<Gitignore>>>,
    /// By directory, the top of the repository it is in.
    tops: HashMap<PathBuf, Option<PathBuf>>,
    /// Every `.gitignore` looked for, with its text.
    read: BTreeMap<PathBuf, Option<String>>,
    /// Every `.git` looked for, with whether it was there.
    looked: BTreeMap<PathBuf, bool>,
}

impl Gitignores {
    /// Whether a pattern ignores the entry at `path` (absolute, normalized)
    /// itself. The directories it is in aren't asked about: a walk doesn't
    /// enter an ignored one.
    pub fn ignores_entry(&mut self, path: &Path, is_dir: bool) -> bool {
        let Some(parent) = path.parent() else {
            return false;
        };
        let Some(top) = self.top(parent) else {
            return false;
        };
        for dir in parent.ancestors() {
            if let Some(file) = self.file(dir) {
                let found = file.matched(path, is_dir);
                if !found.is_none() {
                    return found.is_ignore();
                }
            }
            if dir == top {
                break;
            }
        }
        false
    }

    /// Whether the file at `path`, or a directory it is in strictly below
    /// `top` (both absolute and normalized), is ignored.
    pub fn ignores_below(&mut self, path: &Path, top: &Path) -> bool {
        if !path.starts_with(top) {
            return false;
        }
        let entries: Vec<&Path> = path.ancestors().take_while(|at| *at != top).collect();
        // From the outside in: nothing below an ignored directory is taken
        // back.
        entries
            .into_iter()
            .rev()
            .any(|at| self.ignores_entry(at, at != path))
    }

    /// The nearest directory at or above `dir` with a `.git`.
    pub fn top(&mut self, dir: &Path) -> Option<PathBuf> {
        if let Some(top) = self.tops.get(dir) {
            return top.clone();
        }
        let git = dir.join(".git");
        let here = git.exists();
        self.looked.insert(git, here);
        let top = if here {
            Some(dir.to_owned())
        } else {
            dir.parent().and_then(|parent| self.top(parent))
        };
        self.tops.insert(dir.to_owned(), top.clone());
        top
    }

    /// The `.gitignore` files looked for, with their texts.
    pub fn read(&self) -> &BTreeMap<PathBuf, Option<String>> {
        &self.read
    }

    /// The `.git` entries looked for, with whether they were there.
    pub fn looked(&self) -> &BTreeMap<PathBuf, bool> {
        &self.looked
    }

    /// The matcher of the `.gitignore` in `dir`.
    fn file(&mut self, dir: &Path) -> Option<Rc<Gitignore>> {
        if let Some(file) = self.files.get(dir) {
            return file.clone();
        }
        let path = dir.join(".gitignore");
        self.read
            .insert(path.clone(), std::fs::read_to_string(&path).ok());
        // A line git can't read is left out; the others count.
        let file = path.is_file().then(|| {
            let mut builder = GitignoreBuilder::new(dir);
            let _ = builder.add(&path);
            Rc::new(builder.build().unwrap_or_else(|_| Gitignore::empty()))
        });
        self.files.insert(dir.to_owned(), file.clone());
        file
    }
}
