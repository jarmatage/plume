//! The search for the uses of a name in the text of a file.

use super::{Family, Found, Ident, Place, UseKind, Wanted, ident_of, place};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use plume_syntax::{TextRange, TextSize, WordShape, normalize_line_endings, split_bom};

use crate::bind::link_of;
use crate::build::analyze;
use crate::model::{Reach, Target as CallTarget, VarEventKind, value_at};
use crate::navigate::{Facts, Navigation, Origin, Referent, Unreached};
use crate::shadow::parse_source;
use crate::workspace::{FileContext, Resolved, SummaryCache};

/// What the text scan of one file found.
#[derive(Default)]
pub(super) struct FileScan {
    /// The occurrences navigation names.
    pub(super) found: Vec<Found>,
    /// The occurrences no word names, outside comments.
    pub(super) unresolved: Vec<TextRange>,
}

/// What an occurrence of the wanted tail is.
enum At {
    /// A word that names something with uses.
    Found(Box<Found>),
    /// A word that names something with none, or the part of a word that
    /// another occurrence finds.
    Nothing,
    /// Nothing names it.
    Unnamed,
}

/// The characters a whole-word occurrence may be next to.
fn is_boundary(c: char) -> bool {
    c.is_whitespace() || "$[]{}\";\\()".contains(c)
}

/// The occurrences of `name` in `text` that stand as a whole word: with the
/// text's start or end, whitespace, or one of `$ [ ] { } " ; \ ( )` on
/// each side; on the left also a `::` and the qualifier before it. For a
/// `variable`, on the right any character that isn't a letter, a digit, `_`
/// or the start of `::`, as `$x+1` ends the name at `+`.
pub(super) fn occurrences(text: &str, name: &str, variable: bool) -> Vec<TextRange> {
    let boundary_before = |at: usize| text[..at].chars().next_back().is_none_or(is_boundary);
    let left_ok = |at: usize| {
        if boundary_before(at) {
            return true;
        }
        let Some(before) = text[..at].strip_suffix("::") else {
            return false;
        };
        let start = before
            .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == ':')
            .len();
        boundary_before(start)
    };
    text.match_indices(name)
        .filter(|&(at, _)| {
            let end = at + name.len();
            let rest = &text[end..];
            // A variable's name ends at any character `$` doesn't read.
            let right_ok = if variable {
                rest.chars().next().is_none_or(|c| {
                    !(c.is_ascii_alphanumeric() || c == '_' || rest.starts_with("::"))
                })
            } else {
                rest.chars().next().is_none_or(is_boundary)
            };
            left_ok(at) && right_ok
        })
        .filter_map(|(at, _)| {
            let start = TextSize::try_from(at).ok()?;
            Some(TextRange::at(start, TextSize::try_from(name.len()).ok()?))
        })
        .collect()
}

/// Where the tail of `written` is inside the word at `word`: the name the
/// word was read from, after an optional `$`, `${`, brace or quote.
pub(super) fn name_range(
    text: &str,
    word: TextRange,
    written: &str,
    tail: &str,
) -> Option<TextRange> {
    let slice = text.get(usize::from(word.start())..usize::from(word.end()))?;
    for prefix in ["", "{", "\"", "$", "${"] {
        if slice
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(written))
        {
            let start = usize::from(word.start()) + prefix.len() + written.len() - tail.len();
            let start = TextSize::try_from(start).ok()?;
            return Some(TextRange::at(start, TextSize::try_from(tail.len()).ok()?));
        }
    }
    None
}

impl Navigation<'_> {
    /// The word `occurrence` is in, when it is a literal of
    /// `namespace export` or `namespace import` that names a proc, or the
    /// other-variable word of an `upvar` that links a global.
    fn extra_word(
        &self,
        facts: &Facts<'_>,
        text: &str,
        occurrence: TextRange,
        tail: &str,
        path: Option<&Path>,
    ) -> Option<Found> {
        let literal =
            |c: &crate::model::Command, i: usize| value_at(&c.shapes, i).map(str::to_owned);
        let (id, command) = self
            .model
            .commands
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.placement.foreign && c.node.text_range().contains_range(occurrence))
            .min_by_key(|(_, c)| c.node.text_range().len())?;
        let name = command
            .name
            .as_deref()
            .map(|n| n.strip_prefix("::").unwrap_or(n));
        if name == Some("namespace")
            && command.target == CallTarget::Signature
            && matches!(literal(command, 1).as_deref(), Some("export" | "import"))
        {
            let (i, word) = command
                .words
                .iter()
                .enumerate()
                .skip(2)
                .find(|(_, w)| w.text_range().contains_range(occurrence))?;
            let written = literal(command, i)?;
            let referent = self.call(facts, &command.namespace, &written, None)?;
            let Referent::Procs(_) = &referent else {
                return None;
            };
            let (ident, _) = ident_of(
                self.model,
                &referent,
                &Origin::Script {
                    name: written.clone(),
                    holder: None,
                },
                path,
            )?;
            return Some(Found {
                word: word.text_range(),
                name: name_range(text, word.text_range(), &written, tail),
                kind: UseKind::Other,
                ident,
                caller: None,
                names: Vec::new(),
                scope: None,
                lookup: None,
            });
        }
        // The other word of `upvar #0 other local`: a use of the global.
        for e in self
            .model
            .events
            .iter()
            .filter(|e| e.kind == VarEventKind::Link)
        {
            if e.command != id {
                continue;
            }
            let Some(target) = link_of(self.model, e).and_then(|l| l.target) else {
                continue;
            };
            let Some(at) = command.words.iter().position(|w| w.text_range() == e.range) else {
                continue;
            };
            let other = command.words.get(at.checked_sub(1)?)?;
            if !other.text_range().contains_range(occurrence) {
                continue;
            }
            let written = literal(command, at - 1)?;
            return Some(Found {
                word: other.text_range(),
                name: name_range(text, other.text_range(), &written, tail),
                kind: UseKind::Other,
                ident: Ident::Key(format!("g:{target}")),
                caller: None,
                names: Vec::new(),
                scope: None,
                lookup: None,
            });
        }
        None
    }

    /// The whole-word occurrences of the wanted tail in `text`, the text of
    /// this file: those navigation names, with what they name, and those
    /// nothing names.
    pub(super) fn scan(
        &self,
        facts: &Facts<'_>,
        text: &str,
        wanted: &Wanted,
        path: Option<&Path>,
    ) -> FileScan {
        let mut scan = FileScan::default();
        let mut holders: Option<HashMap<TextRange, usize>> = None;
        let mut unreached = Vec::new();
        for occurrence in occurrences(text, &wanted.tail, wanted.is_variable()) {
            if self.model.never_runs(occurrence) {
                unreached.push(occurrence);
                continue;
            }
            if self.in_comment(occurrence.start()) {
                continue;
            }
            match self.at_occurrence(facts, text, occurrence, wanted, path, &mut holders) {
                At::Found(found) => scan.found.push(*found),
                At::Nothing => {}
                At::Unnamed => {
                    if wanted.family != Family::Method || self.may_be_method(text, occurrence) {
                        scan.unresolved.push(occurrence);
                    }
                }
            }
        }
        if !unreached.is_empty() {
            self.scan_unreached(&unreached, text, wanted, path, &mut scan);
        }
        scan
    }

    /// The uses in text that never runs, as the second model reads it. Only
    /// what it proves counts: the words are there to be renamed when the
    /// code is switched on again, and none of them stands in the way.
    fn scan_unreached(
        &self,
        occurrences: &[TextRange],
        text: &str,
        wanted: &Wanted,
        path: Option<&Path>,
        scan: &mut FileScan,
    ) {
        let unreached = Unreached::of(self);
        let second = unreached.navigation(self);
        let facts = second.facts();
        let mut holders: Option<HashMap<TextRange, usize>> = None;
        for &occurrence in occurrences {
            if second.in_comment(occurrence.start()) {
                continue;
            }
            let found = second.at_occurrence(&facts, text, occurrence, wanted, path, &mut holders);
            if let At::Found(found) = found
                && found.name.is_some()
            {
                let ident = match found.ident {
                    Ident::Defs(sites) if found.kind == UseKind::Definition => Ident::Defs(
                        Navigation::with_the_others(&facts, sites, &found.names, path),
                    ),
                    ident => ident,
                };
                scan.found.push(Found {
                    ident,
                    names: Vec::new(),
                    scope: None,
                    lookup: None,
                    ..*found
                });
            }
        }
    }

    /// `sites` with every definition of the procs `names`: the name word of
    /// a `proc` names that definition alone, and no call that runs may tell
    /// that one in an arm that never does is the same proc.
    fn with_the_others(
        facts: &Facts<'_>,
        mut sites: BTreeSet<Place>,
        names: &[String],
        path: Option<&Path>,
    ) -> BTreeSet<Place> {
        for name in names {
            let definitions = facts.table().definitions("::", name);
            sites.extend(
                definitions
                    .into_iter()
                    .filter_map(|at| Navigation::info(facts, at))
                    .map(|proc| place(path, &proc.site)),
            );
        }
        sites
    }

    /// What the occurrence of the wanted tail is.
    fn at_occurrence(
        &self,
        facts: &Facts<'_>,
        text: &str,
        occurrence: TextRange,
        wanted: &Wanted,
        path: Option<&Path>,
        holders: &mut Option<HashMap<TextRange, usize>>,
    ) -> At {
        let tail = wanted.tail.as_str();
        let named = self
            .named_origin(facts, occurrence.start())
            .filter(|(named, _)| named.range.contains_range(occurrence));
        let Some((named, origin)) = named else {
            let Some(found) = self.extra_word(facts, text, occurrence, tail, path) else {
                return At::Unnamed;
            };
            if found.name.is_none_or(|name| name == occurrence) {
                return At::Found(Box::new(found));
            }
            return At::Nothing;
        };
        let Some((ident, _)) = ident_of(self.model, &named.referent, &origin, path) else {
            return At::Nothing;
        };
        let name = self
            .written(&origin)
            .and_then(|written| name_range(text, named.range, &written, tail));
        // The tail of the name is another occurrence of the same word,
        // which finds it in its own right.
        if name.is_some_and(|name| name != occurrence) {
            return At::Nothing;
        }
        let kind = self.use_kind(&named, &origin);
        let caller = (kind == UseKind::Call).then(|| {
            let holders = holders.get_or_insert_with(|| self.holders());
            self.caller_of(facts, holders, &origin)
        });
        let qualified = match &named.referent {
            Referent::Procs(procs) => procs.iter().map(|p| p.qualified.clone()).collect(),
            _ => Vec::new(),
        };
        At::Found(Box::new(Found {
            word: named.range,
            name,
            kind,
            ident,
            caller,
            names: qualified,
            scope: match &origin {
                Origin::Variable(o) => Some(o.scope),
                _ => None,
            },
            lookup: match &origin {
                Origin::Word { command, word: 0 } if kind == UseKind::Call => {
                    let relative = self
                        .written(&origin)
                        .is_some_and(|written| !written.contains("::"));
                    self.model
                        .commands
                        .get(*command)
                        .filter(|_| relative)
                        .map(|c| c.namespace.clone())
                }
                _ => None,
            },
        }))
    }

    /// The scan of another file of the workspace, from the text the last
    /// build read; `None` when it didn't read it, or the text doesn't hold
    /// the tail.
    pub(super) fn scan_other(
        &self,
        texts: &SummaryCache,
        path: &Path,
        wanted: &Wanted,
    ) -> Option<FileScan> {
        // Only a file that holds the tail as a word is read.
        let (tail, variable) = (wanted.tail.as_str(), wanted.is_variable());
        let holds = |raw: &str| raw.contains(tail) && !occurrences(raw, tail, variable).is_empty();
        self.in_other(texts, path, &holds, |navigation, facts, text| {
            navigation.scan(facts, text, wanted, Some(path))
        })
    }

    /// Runs `f` on the navigation of another file of the workspace, from
    /// the text the last build read, when `holds` accepts that text.
    fn in_other<R>(
        &self,
        texts: &SummaryCache,
        path: &Path,
        holds: &dyn Fn(&str) -> bool,
        f: impl FnOnce(&Navigation<'_>, &Facts<'_>, &str) -> R,
    ) -> Option<R> {
        let (raw, registry) = texts.source(path)?;
        if !holds(raw) {
            return None;
        }
        let (_, body) = split_bom(raw);
        let text = normalize_line_endings(body);
        let parsed = parse_source(&text, registry);
        let model = analyze(&parsed, registry);
        let navigation = Navigation {
            model: &model,
            registry,
            path: Some(path),
            workspace: self.workspace,
        };
        let facts = navigation.facts();
        Some(f(&navigation, &facts, &text))
    }

    /// Runs `f` on this file and on each other own file whose text `holds`
    /// accepts, in that order, until it gives something. `f` is told the
    /// path of the file as an answer gives it: `None` for this file.
    pub(super) fn in_files<R>(
        &self,
        facts: &Facts<'_>,
        texts: Option<&SummaryCache>,
        holds: &dyn Fn(&str) -> bool,
        mut f: impl FnMut(&Navigation<'_>, &Facts<'_>, &str, Option<PathBuf>) -> Option<R>,
    ) -> Option<R> {
        let text = self.model.scopes.first()?.body.text().to_string();
        if holds(&text)
            && let Some(found) = f(self, facts, &text, None)
        {
            return Some(found);
        }
        let (texts, workspace) = texts.zip(self.workspace)?;
        for other in workspace.own_paths() {
            if Some(other.as_path()) == self.path {
                continue;
            }
            let found = self
                .in_other(texts, &other, holds, |navigation, facts, text| {
                    f(navigation, facts, text, Some(other.clone()))
                })
                .flatten();
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// Whether the words of a command are plain values: it calls a proc, of
    /// this file or one it sees, that links no name of its caller's frame and
    /// runs nothing there, neither itself nor through what it calls.
    fn is_string_argument(
        &self,
        facts: &Facts<'_>,
        context: Option<&FileContext>,
        command: usize,
    ) -> bool {
        let Some(c) = self.model.commands.get(command) else {
            return false;
        };
        let name = c.shapes.first().and_then(WordShape::value);
        let reaches = |name: &str| {
            context.is_some_and(|context| context.call_reaches(&c.namespace, name, true))
        };
        match (&c.target, name) {
            (CallTarget::Proc(id), name) => {
                self.model
                    .proc_reach
                    .get(*id)
                    .is_some_and(|reach| *reach == Reach::default())
                    && !name.is_some_and(reaches)
            }
            (CallTarget::Unknown, Some(name)) => {
                // A `rename` or an alias may have replaced the proc.
                context.is_some_and(|context| {
                    matches!(
                        context.resolve_command(&c.namespace, name),
                        Resolved::Proc { .. }
                    )
                }) && !facts.table().definitions(&c.namespace, name).is_empty()
                    && !reaches(name)
            }
            _ => false,
        }
    }

    /// The places of the guessed words of a local: the bare words and
    /// mentions of its name that plume only guesses are it.
    pub(super) fn guessed(&self, facts: &Facts<'_>, scope: usize, name: &str) -> Vec<TextRange> {
        let words: Vec<_> = self
            .model
            .scope_events(scope)
            .filter(|e| {
                e.name == name
                    && e.guessed
                    && !e.range.is_empty()
                    && matches!(e.kind, VarEventKind::PossibleWrite | VarEventKind::Mention)
            })
            .collect();
        // What the files the document sees add to a callee's reach.
        let context = self
            .workspace
            .zip(self.path)
            .filter(|_| !words.is_empty())
            .map(|(workspace, path)| workspace.context(path));
        words
            .into_iter()
            .filter(|e| !self.is_string_argument(facts, context.as_ref(), e.command))
            .map(|e| e.range)
            .collect()
    }

    /// The words of the file that hold a script run later at the global
    /// level, though plume can't see into their command: of `bind`, of
    /// `X bind`, and after an option that ends in `command`.
    pub(crate) fn callbacks(&self) -> Vec<TextRange> {
        let model = self.model;
        let starts: HashSet<TextSize> = model.possible_scripts.iter().map(|s| s.offset).collect();
        let mut out = Vec::new();
        let commands = model.commands.iter().map(|c| {
            let at = c.node.text_range().start();
            (&c.words, &c.shapes, at, c.node.text_range().start())
        });
        let possible = model.possible_commands.iter().filter_map(|c| {
            let parsed = c.words.first()?.parent()?.text_range().start();
            Some((&c.words, &c.shapes, c.range.start(), parsed))
        });
        for (words, shapes, at, parsed) in commands.chain(possible) {
            let literal = |i: usize| value_at(shapes, i);
            let bind = literal(0).is_some_and(|n| n.strip_prefix("::").unwrap_or(n) == "bind")
                || literal(1) == Some("bind");
            for (i, word) in words.iter().enumerate().skip(1) {
                let option =
                    literal(i - 1).is_some_and(|o| o.starts_with('-') && o.ends_with("command"));
                let range = word.text_range() - parsed + at;
                if (bind || option) && starts.contains(&(range.start() + TextSize::of('{'))) {
                    out.push(range);
                }
            }
        }
        out
    }
}
