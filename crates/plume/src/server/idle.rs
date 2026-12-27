//! The read of a quiet time: everything the last pass read or asked about is
//! read or asked again, in short slices, and a pass is owed only when an
//! answer is another. A pass that read everything itself held up an edit
//! that arrived during it for as long as the whole workspace takes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use plume_analysis::{SummaryCache, may_provide};

use crate::files::Walking;
use crate::host::{Answer, Answers, Descent, FsHost, Question, default_auto_path};
use crate::settings::{Probes, Session};
use crate::workspace::Walked;

/// What an interpreter said when it was asked on a thread of its own.
type Said = (String, Option<Vec<PathBuf>>);

/// What is left to compare, in the order it is compared.
#[derive(Default)]
pub(super) struct IdleRead {
    /// The files the session read or looked for, with their texts.
    files: Vec<(PathBuf, Option<String>)>,
    /// The entries it looked for, with whether they were there.
    exists: Vec<(PathBuf, bool)>,
    /// The roots whose walk isn't started, and the walk under way.
    roots: Vec<PathBuf>,
    walking: Option<Walking>,
    /// What the walks found now, and what the last full pass's did; `None`
    /// once compared, or with no workspace.
    walked: Option<(Walked, Walked)>,
    /// The files of the workspace that no open document replaces.
    texts: Vec<PathBuf>,
    /// The ignored files that had no package to give.
    passed_over: Vec<PathBuf>,
    answers: Vec<((Question, PathBuf), Answer)>,
    /// The walk below a directory under way, and what it gave the build.
    descending: Option<(Descent, Answer)>,
    /// The interpreters that failed and are due again.
    interpreters: Vec<String>,
    asking: Option<Receiver<Said>>,
    overlays: BTreeMap<PathBuf, String>,
    changes: Changes,
}

/// What a read found to be another.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    /// Something that only a full pass takes in.
    pub(super) full: bool,
    /// The files of the workspace whose text is another.
    pub(super) changed: BTreeSet<PathBuf>,
}

/// Where a slice left the read.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Slice {
    /// There is more to compare.
    Working,
    /// An interpreter hasn't answered yet.
    Waiting,
    Done(Changes),
}

/// What the last full pass left to compare with.
pub(super) struct Snapshot<'a> {
    pub(super) probes: &'a Probes,
    pub(super) answers: &'a Answers,
    /// The roots of the workspace and what their walk found.
    pub(super) walk: Option<(&'a [PathBuf], &'a Walked)>,
}

impl IdleRead {
    pub(super) fn new(
        last: &Snapshot<'_>,
        session: &Session,
        cache: &SummaryCache,
        overlays: BTreeMap<PathBuf, String>,
    ) -> IdleRead {
        // Each list is taken from its end.
        let mut read = IdleRead {
            files: last.probes.files.clone().into_iter().rev().collect(),
            exists: last.probes.exists.clone().into_iter().rev().collect(),
            answers: last.answers.0.clone().into_iter().rev().collect(),
            interpreters: session.due_interpreters(Instant::now()),
            ..IdleRead::default()
        };
        if let Some((roots, walked)) = last.walk {
            read.roots = roots.iter().rev().cloned().collect();
            let expected = Walked {
                files: walked.files.clone(),
                ignored: walked.ignored.clone(),
            };
            read.walked = Some((Walked::default(), expected));
            read.texts = cache
                .paths()
                .filter(|path| !overlays.contains_key(*path))
                .map(PathBuf::from)
                .collect();
            read.passed_over = cache.passed_over().map(PathBuf::from).collect();
        }
        read.overlays = overlays;
        read
    }

    /// Compares for `time`, one thing at least. `cache` is the one the read
    /// was made with.
    pub(super) fn slice(
        &mut self,
        session: &mut Session,
        cache: &SummaryCache,
        time: Duration,
    ) -> Slice {
        let end = Instant::now() + time;
        loop {
            match self.step(session, cache) {
                Slice::Working if Instant::now() < end => {}
                other => return other,
            }
        }
    }

    /// Compares one thing.
    fn step(&mut self, session: &mut Session, cache: &SummaryCache) -> Slice {
        if let Some((path, text)) = self.files.pop() {
            if std::fs::read_to_string(path).ok() != text {
                return self.full();
            }
        } else if let Some((path, there)) = self.exists.pop() {
            if path.exists() != there {
                return self.full();
            }
        } else if self.walked.is_some() {
            return self.walk(session);
        } else if let Some(path) = self.texts.pop() {
            self.compare_text(cache, path);
        } else if let Some(path) = self.passed_over.pop() {
            let text = std::fs::read(path).unwrap_or_default();
            if may_provide(&String::from_utf8_lossy(&text)) {
                return self.full();
            }
        } else if let Some((descent, _)) = &mut self.descending {
            if !descent.step()
                && let Some((descent, answer)) = self.descending.take()
            {
                let (files, complete) = descent.finish(&self.overlays);
                if Answer::Below(files, complete) != answer {
                    return self.full();
                }
            }
        } else if let Some(((question, path), answer)) = self.answers.pop() {
            if question == Question::Below {
                self.descending = Some((Descent::new(&path), answer));
                return Slice::Working;
            }
            let mut host = FsHost {
                session,
                overlays: &self.overlays,
                already_read: &HashMap::new(),
                roots: Vec::new(),
                store: None,
                answers: None,
            };
            if host.ask(question, &path) != answer {
                return self.full();
            }
        } else {
            return self.ask_interpreter(session);
        }
        Slice::Working
    }

    /// Ends the read: only a full pass takes in what differs.
    fn full(&mut self) -> Slice {
        self.changes.full = true;
        Slice::Done(std::mem::take(&mut self.changes))
    }

    /// Takes one step of the walk of the roots, and compares what they hold
    /// after the last.
    fn walk(&mut self, session: &mut Session) -> Slice {
        let Some((found, expected)) = &mut self.walked else {
            return Slice::Working;
        };
        if let Some(walking) = &mut self.walking {
            if !walking.step(session)
                && let Some(walking) = self.walking.take()
            {
                found.add(walking.finish(session), session);
            }
        } else if let Some(root) = self.roots.pop() {
            self.walking = Some(Walking::new(vec![root]));
        } else {
            let same = found == expected;
            self.walked = None;
            if !same {
                return self.full();
            }
        }
        Slice::Working
    }

    /// Compares the text on disk of a file of the workspace with the one
    /// summarized.
    fn compare_text(&mut self, cache: &SummaryCache, path: PathBuf) {
        // As a build reads it (`FsHost::read`).
        let now = std::fs::metadata(&path)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .and_then(|_| std::fs::read(&path).ok());
        match now {
            Some(bytes) => {
                if cache.text(&path) != Some(&*String::from_utf8_lossy(&bytes)) {
                    self.changes.changed.insert(path);
                }
            }
            // An unreadable file is held as an empty one.
            None => self.changes.full |= cache.text(&path) != Some(""),
        }
    }

    /// Asks the next interpreter that is due, or takes what it said: it may
    /// take two seconds, so it is asked on a thread of its own.
    fn ask_interpreter(&mut self, session: &mut Session) -> Slice {
        if let Some(asking) = &self.asking {
            match asking.try_recv() {
                Ok((tclsh, dirs)) => {
                    self.changes.full |= dirs.is_some();
                    session.answered(tclsh, dirs, Instant::now());
                    self.asking = None;
                }
                Err(TryRecvError::Empty) => return Slice::Waiting,
                Err(TryRecvError::Disconnected) => self.asking = None,
            }
        } else if let Some(tclsh) = self.interpreters.pop() {
            let (sender, receiver) = mpsc::channel();
            let cwd = session.cwd().to_owned();
            thread::spawn(move || {
                let dirs = default_auto_path(&tclsh, &cwd);
                // The read may have been dropped.
                let _ = sender.send((tclsh, dirs));
            });
            self.asking = Some(receiver);
            return Slice::Waiting;
        } else {
            return Slice::Done(std::mem::take(&mut self.changes));
        }
        Slice::Working
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::InputArgs;

    fn session(dir: &std::path::Path) -> Session {
        Session::with_user(dir.to_owned(), None, &InputArgs::default()).unwrap()
    }

    #[test]
    fn a_slice_whose_time_is_up_does_one_step() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session(dir.path());
        let cache = SummaryCache::new();
        let mut read = IdleRead {
            exists: ["a", "b", "c"]
                .map(|name| (dir.path().join(name), false))
                .into(),
            ..IdleRead::default()
        };
        for left in [2, 1, 0] {
            let slice = read.slice(&mut session, &cache, Duration::ZERO);
            assert_eq!((slice, read.exists.len()), (Slice::Working, left));
        }
        let done = read.slice(&mut session, &cache, Duration::ZERO);
        assert_eq!(done, Slice::Done(Changes::default()));
    }

    /// The first difference that asks for a full pass ends the read.
    #[test]
    fn a_probe_that_differs_ends_the_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = session(dir.path());
        let cache = SummaryCache::new();
        std::fs::write(dir.path().join("here"), "").unwrap();
        let mut read = IdleRead {
            files: vec![
                (dir.path().join("other"), None),
                (dir.path().join("here"), None),
            ],
            ..IdleRead::default()
        };
        let done = read.slice(&mut session, &cache, Duration::from_secs(60));
        let full = Changes {
            full: true,
            ..Changes::default()
        };
        assert_eq!((done, read.files.len()), (Slice::Done(full), 1));
    }
}
