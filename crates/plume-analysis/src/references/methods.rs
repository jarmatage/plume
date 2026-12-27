//! What renaming a method takes: every definition of a class hierarchy, and
//! the words that name the method without calling it.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, TextSize, WordShape};

use super::scan::occurrences;
use super::{Place, Refusal, Search, place};
use crate::model::{ClassDef, ObjectMethods};
use crate::navigate::{Facts, Navigation, Referent, Site};
use crate::workspace::{ClassTable, SummaryCache, Workspace};

/// The methods every object or class has, which a rename would hide.
const RESERVED: [&str; 9] = [
    "<cloned>",
    "create",
    "createWithNamespace",
    "destroy",
    "eval",
    "new",
    "unknown",
    "variable",
    "varname",
];

/// A method as its hierarchy has it.
pub(super) struct MethodFamily {
    /// Every definition of the method in a class of the hierarchy.
    pub(super) defs: BTreeSet<Place>,
    /// The words of `export`, `filter` and the like that name it.
    pub(super) words: Vec<Site>,
    /// The classes of the hierarchy.
    classes: HashSet<String>,
}

/// Whether a method of this name may be renamed, and may be the new name.
pub(super) fn renamable_method(name: &str) -> bool {
    !RESERVED.contains(&name)
}

/// Whether the two names are both exported by default, or both not: `TclOO`
/// exports a method whose name begins with a lowercase letter.
pub(super) fn same_export(old: &str, new: &str) -> bool {
    let lower = |name: &str| name.starts_with(|c: char| c.is_ascii_lowercase());
    lower(old) == lower(new)
}

/// The word of `export` or the like that holds `name`, as the name part.
fn name_part(word: TextRange, name: &str) -> TextRange {
    let len = TextSize::of(name);
    if word.len() == len {
        word
    } else {
        TextRange::at(word.start() + TextSize::from(1), len)
    }
}

impl Navigation<'_> {
    /// The class definitions of this file and of every other file of the
    /// workspace, with their paths (`None` for this file).
    fn all_classes(&self) -> Vec<(Option<PathBuf>, &ClassDef)> {
        let mut out: Vec<_> = self.model.classes.iter().map(|c| (None, c)).collect();
        if let Some(workspace) = self.workspace {
            for (path, summary) in workspace.summaries() {
                if Some(path) != self.path {
                    out.extend(
                        summary
                            .classes
                            .iter()
                            .map(|c| (Some(path.to_path_buf()), c)),
                    );
                }
            }
        }
        out
    }

    /// The method `name` of the hierarchy of the classes that the word asked
    /// about names it in.
    ///
    /// # Errors
    ///
    /// [`Refusal::NotRenamed`] for a method of one object, and
    /// [`Refusal::Unproven`] when part of the hierarchy can't be read.
    pub(super) fn method_family(
        &self,
        facts: &Facts<'_>,
        search: &Search,
    ) -> Result<MethodFamily, Refusal> {
        let name = search.wanted.tail.as_str();
        let Referent::Methods(targets) = &search.named.referent else {
            return Err(Refusal::NotRenamed);
        };
        let all = self.workspace.map(Workspace::hierarchies);
        let table: &ClassTable = all.as_ref().unwrap_or_else(|| facts.classes());
        let defs = self.all_classes();
        let known: HashSet<&str> = defs.iter().map(|(_, d)| d.name.as_str()).collect();
        let mut classes: HashSet<String> = HashSet::new();
        let mut work: Vec<String> = Vec::new();
        for target in targets {
            let class = target.class.trim_start_matches("::");
            // A method `oo::objdefine` gives one object.
            if !known.contains(class) {
                return Err(Refusal::NotRenamed);
            }
            work.push(class.to_owned());
        }
        while let Some(class) = work.pop() {
            if matches!(class.as_str(), "oo::object" | "oo::class")
                || !classes.insert(class.clone())
            {
                continue;
            }
            work.extend(table.order(&class));
            work.extend(table.subclasses(&class));
        }
        let asked = targets.first().map(|t| t.site.clone());
        let mut family = MethodFamily {
            defs: BTreeSet::new(),
            words: Vec::new(),
            classes,
        };
        let mut unread: Vec<Site> = Vec::new();
        for (path, def) in &defs {
            if !family.classes.contains(&def.name) {
                continue;
            }
            let site = |range: TextRange| Site {
                path: path.clone(),
                range,
            };
            if def.unnamed_methods || def.dynamic.supers || table.unresolved(&def.name) {
                let at = def
                    .created_at
                    .first()
                    .copied()
                    .or_else(|| def.methods.first().map(|m| m.word));
                unread.extend(at.map(site).or_else(|| asked.clone()));
            }
            for m in def.methods.iter().filter(|m| m.name == name) {
                family.defs.insert(place(self.path, &site(m.word)));
            }
            family.words.extend(
                def.method_words
                    .iter()
                    .filter(|(word, _)| word == name)
                    .map(|&(_, range)| site(name_part(range, name))),
            );
        }
        // An object of the hierarchy, or of a class plume doesn't know, may
        // have a method of its own of that name.
        for (path, record) in self.all_object_methods() {
            let of = table.object_classes(&record.object);
            if of.is_empty() || of.iter().any(|c| family.classes.contains(c)) {
                unread.extend(
                    record
                        .methods
                        .iter()
                        .filter(|m| m.name == name)
                        .map(|m| Site {
                            path: path.clone(),
                            range: m.word,
                        }),
                );
            }
        }
        if unread.is_empty() {
            Ok(family)
        } else {
            unread.sort_by(|a, b| (&a.path, a.range.start()).cmp(&(&b.path, b.range.start())));
            unread.dedup();
            Err(Refusal::Unproven(unread))
        }
    }

    /// The `oo::objdefine` records of this file and of every other one.
    fn all_object_methods(&self) -> Vec<(Option<PathBuf>, &ObjectMethods)> {
        let mut out: Vec<_> = self
            .model
            .object_methods
            .iter()
            .map(|o| (None, o))
            .collect();
        if let Some(workspace) = self.workspace {
            for (path, summary) in workspace.summaries() {
                if Some(path) != self.path {
                    out.extend(
                        summary
                            .object_methods
                            .iter()
                            .map(|o| (Some(path.to_path_buf()), o)),
                    );
                }
            }
        }
        out
    }

    /// The place where the hierarchy of `family` has a method `new`.
    pub(super) fn method_taken(
        &self,
        facts: &Facts<'_>,
        family: &MethodFamily,
        new: &str,
        texts: Option<&SummaryCache>,
    ) -> Option<Site> {
        // A class with its own `unknown` may answer a call of any name.
        let answers = self.all_classes().into_iter().any(|(_, def)| {
            family.classes.contains(&def.name) && def.methods.iter().any(|m| m.name == "unknown")
        });
        if answers {
            let holds = |raw: &str| raw.contains(new);
            let called = self.in_files(facts, texts, &holds, |navigation, _, text, path| {
                let range = occurrences(text, new, false)
                    .into_iter()
                    .find(|o| !navigation.in_comment(o.start()))?;
                Some(Site { path, range })
            });
            if called.is_some() {
                return called;
            }
        }
        self.all_classes()
            .into_iter()
            .filter(|(_, def)| family.classes.contains(&def.name))
            .find_map(|(path, def)| {
                let method = def.methods.iter().find(|m| m.name == new).map(|m| m.word);
                let word = def
                    .method_words
                    .iter()
                    .find(|(word, _)| word == new)
                    .map(|&(_, range)| range);
                method.or(word).map(|range| Site { path, range })
            })
    }

    /// Whether the word `occurrence`, which names nothing plume knows, may
    /// be the name of a method a call passes on: a whole argument of a
    /// command that isn't a subcommand, a variable name or a parameter list.
    pub(super) fn may_be_method(&self, text: &str, occurrence: TextRange) -> bool {
        let holds = |word: TextRange| {
            let whole = TextRange::new(
                occurrence.start().checked_sub(1.into()).unwrap_or_default(),
                occurrence.end() + TextSize::from(1),
            );
            word == occurrence
                || (word == whole
                    && text
                        .get(usize::from(word.start())..usize::from(word.end()))
                        .is_some_and(|w| w.starts_with(['{', '"'])))
        };
        let in_file = self.model.commands.iter().any(|c| {
            c.words.iter().enumerate().skip(1).any(|(i, word)| {
                holds(word.text_range())
                    && !matches!(
                        c.binding.as_ref().and_then(|b| b.roles.get(i)),
                        Some(
                            Role::Subcommand
                                | Role::Arg(
                                    ArgType::Var(_) | ArgType::VarList(_) | ArgType::ParamList
                                )
                        )
                    )
            })
        });
        follows_a_call(text, occurrence)
            || (self.computes_methods() && self.in_data(occurrence))
            || in_file
            || self.model.possible_commands.iter().any(|c| {
                let Some(parsed) = c.words.first().and_then(SyntaxNode::parent) else {
                    return false;
                };
                c.words.iter().enumerate().skip(1).any(|(i, word)| {
                    let range = word.text_range() - parsed.text_range().start() + c.range.start();
                    i >= c.path.len() && holds(range)
                })
            })
    }

    /// Whether some call of the file computes the method of its own object
    /// (`my $s`): any name the file holds as data may then be the one.
    fn computes_methods(&self) -> bool {
        let computes = |shapes: &[WordShape]| {
            matches!(shapes, [first, second, ..]
                if first.value() == Some("my") && second.value().is_none())
        };
        self.model.commands.iter().any(|c| computes(&c.shapes))
            || self
                .model
                .possible_commands
                .iter()
                .any(|c| computes(&c.shapes))
    }

    /// Whether `occurrence` is in a braced word that isn't a script, an
    /// expression or a parameter list, such as `{a b}` of a `foreach`.
    fn in_data(&self, occurrence: TextRange) -> bool {
        let innermost = self
            .model
            .commands
            .iter()
            .flat_map(|c| c.words.iter().enumerate().map(move |(i, w)| (c, i, w)))
            .filter(|(_, _, w)| w.text_range().contains_range(occurrence))
            .min_by_key(|(_, _, w)| w.text_range().len());
        innermost.is_some_and(|(c, i, word)| {
            word.kind() == SyntaxKind::BRACED_WORD
                && !matches!(
                    c.binding.as_ref().and_then(|b| b.roles.get(i)),
                    Some(Role::Arg(
                        ArgType::Script(_) | ArgType::Expr | ArgType::ParamList
                    ))
                )
        })
    }
}

/// Whether the text before `occurrence` on its line reads as the object of
/// a call: `my m`, `$o m` or `[self] m` in a word that is run later (`{my
/// m}`, `"$o m"`).
fn follows_a_call(text: &str, occurrence: TextRange) -> bool {
    let before = &text[..usize::from(occurrence.start())];
    let line = before.rsplit('\n').next().unwrap_or(before);
    let object = line.trim_end_matches([' ', '\t']);
    if object.len() == line.len() {
        return false;
    }
    let last = object
        .rsplit([' ', '\t', '{', '[', '"', ';'])
        .next()
        .unwrap_or_default();
    last == "my" || last.starts_with('$') || last.ends_with(']')
}
