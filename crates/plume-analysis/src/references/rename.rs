//! Rename, and the reasons to refuse it.

use super::methods::{renamable_method, same_export};
use super::scan::{name_range, occurrences};
use super::{Edit, Family, Ident, Refusal, Search, Use, UseKind, Wanted, ident_of, wanted};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use plume_syntax::{TextRange, TextSize, WordShape};

use crate::model::{ScopeKind, value_at};
use crate::names::{qualify, string_match, tail};
use crate::navigate::{Facts, Named, Navigation, Origin, Referent, Site, VariableKind};
use crate::oo::receiver_variable;
use crate::summary::{global_sites, unordered_writes};
use crate::workspace::{SummaryCache, canonical};

impl Navigation<'_> {
    /// Whether what the word names is a kind plume renames.
    fn renamable(named: &Named, wanted: &Wanted) -> Result<(), Refusal> {
        match (&wanted.family, &named.referent) {
            (Family::Proc, _) => Ok(()),
            (Family::Method, _) if renamable_method(&wanted.tail) => Ok(()),
            (Family::Local | Family::Global, Referent::Variable(v)) => match &v.kind {
                // The variable belongs to the object, not to the method.
                VariableKind::Linked { by, .. } if by == "my variable" => Err(Refusal::NotRenamed),
                _ => Ok(()),
            },
            _ => Err(Refusal::NotRenamed),
        }
    }

    /// Whether `new` can be the name of what the word names.
    fn valid_name(named: &Named, wanted: &Wanted, new: &str) -> Result<(), Refusal> {
        let method = wanted.family == Family::Method;
        let valid = if method || wanted.family == Family::Proc {
            !new.starts_with('-')
                && !new.is_empty()
                && (!method || same_export(&wanted.tail, new))
                && new
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        } else {
            // `args` takes the rest of the arguments, in a parameter list
            // only.
            let args = matches!(
                &named.referent,
                Referent::Variable(v)
                    if matches!(v.kind, VariableKind::Param { .. })
                        && (new == "args" || v.name == "args")
            );
            !args && !new.is_empty() && new.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if valid {
            Ok(())
        } else {
            Err(Refusal::InvalidName)
        }
    }

    /// Refuses a name whose definitions, or the places that set it, are
    /// outside the workspace's own files.
    fn outside(&self, search: &Search, texts: Option<&SummaryCache>) -> Result<(), Refusal> {
        let Some(workspace) = self.workspace else {
            return Ok(());
        };
        let variable_sites = match &search.named.referent {
            Referent::Variable(v) if search.wanted.family == Family::Global => v.sites.as_slice(),
            _ => &[],
        };
        let mut outside: Vec<Site> = variable_sites
            .iter()
            .filter(|site| site.path.as_ref().is_some_and(|p| !workspace.is_own(p)))
            .cloned()
            .collect();
        outside.extend(search.defs.iter().filter_map(|(path, start, end)| {
            let path = path.as_ref().filter(|p| !workspace.is_own(p))?;
            let word = TextRange::new((*start).into(), (*end).into());
            // The name part of the word: its tail, when the text says
            // the word ends with it.
            let tail = &search.wanted.tail;
            let range = texts
                .and_then(|t| t.text(path))
                .and_then(|raw| raw.get(usize::from(word.start())..usize::from(word.end())))
                .filter(|w| w.ends_with(tail.as_str()))
                .map_or(word, |_| {
                    let len = TextSize::of(tail.as_str());
                    TextRange::new(word.end() - len, word.end())
                });
            Some(Site {
                path: Some(path.clone()),
                range,
            })
        }));
        outside.sort_by(|a, b| (&a.path, a.range.start()).cmp(&(&b.path, b.range.start())));
        if outside.is_empty() {
            Ok(())
        } else {
            Err(Refusal::Outside(outside))
        }
    }

    /// The place of a proc or class named `qualified` in this file or the
    /// workspace's own files.
    fn existing(&self, facts: &Facts<'_>, qualified: &str) -> Option<Site> {
        let wanted = canonical(qualified);
        let here = facts
            .own
            .iter()
            .find(|p| canonical(&p.qualified) == wanted)
            .map(|p| p.range)
            .or_else(|| {
                self.model
                    .classes
                    .iter()
                    .filter(|c| format!("::{}", c.name) == wanted)
                    .find_map(|c| c.created_at.first().copied())
            });
        if let Some(range) = here {
            return Some(Site { path: None, range });
        }
        let (path, range) = self.workspace?.own_definition(&wanted)?;
        Some(Site {
            path: Some(path).filter(|p| Some(p.as_path()) != self.path),
            range,
        })
    }

    /// The place of the proc, method or file that opens `scope`.
    fn scope_site(&self, scope: usize) -> Option<Site> {
        let s = self.model.scopes.get(scope)?;
        let range = match &s.kind {
            ScopeKind::Proc(proc) => {
                let command = self
                    .model
                    .commands
                    .get(self.model.procs.get(*proc)?.command)?;
                command.words.get(1)?.text_range()
            }
            _ => s.body.text_range(),
        };
        Some(Site { path: None, range })
    }

    /// Whether a variable has no place that sets it.
    fn no_sites(referent: &Referent) -> bool {
        matches!(referent, Referent::Variable(v) if v.sites.is_empty())
    }

    /// The scope of a local where names are used that plume can't see.
    fn dynamic(&self, search: &Search) -> Option<Site> {
        let Origin::Variable(occurrence) = &search.origin else {
            return None;
        };
        if search.wanted.family != Family::Local {
            return None;
        }
        let scope = self.model.scopes.get(occurrence.scope)?;
        (scope.dynamic_reads.is_some() || scope.dynamic_writes.is_some() || scope.class_dependent)
            .then(|| self.scope_site(occurrence.scope))
            .flatten()
    }

    /// The first word of this file, in `text`, that is a variable named
    /// `new` that `clash` accepts.
    fn variable_named(
        &self,
        facts: &Facts<'_>,
        text: &str,
        new: &str,
        clash: &dyn Fn(&Named, &Origin) -> bool,
    ) -> Option<TextRange> {
        occurrences(text, new, true)
            .into_iter()
            .find_map(|occurrence| {
                if self.in_comment(occurrence.start()) {
                    return None;
                }
                let (named, origin) = self
                    .named_origin(facts, occurrence.start())
                    .filter(|(named, _)| named.range.contains_range(occurrence))?;
                clash(&named, &origin).then_some(occurrence)
            })
    }

    /// Refuses a new name that a variable already has: in the scope of a
    /// local, and for a global in any own file, or in a scope that links it.
    fn taken_variable(
        &self,
        facts: &Facts<'_>,
        search: &Search,
        new: &str,
        texts: Option<&SummaryCache>,
    ) -> Result<(), Refusal> {
        let holds = |raw: &str| raw.contains(new) && !occurrences(raw, new, true).is_empty();
        let found = match (&search.wanted.family, &search.origin) {
            (Family::Local, Origin::Variable(own)) => {
                let text = self.model.scopes.first().map(|s| s.body.text().to_string());
                let range = text.and_then(|text| {
                    self.variable_named(facts, &text, new, &|_, origin| {
                        matches!(origin, Origin::Variable(o) if o.scope == own.scope && o.name == new)
                    })
                });
                range.map(|range| Site { path: None, range })
            }
            (Family::Global, _) => {
                let Ident::Key(key) = &search.wanted.ident else {
                    return Ok(());
                };
                let old = key.strip_prefix("g:").unwrap_or(key);
                let namespace = old.rsplit_once("::").map_or("", |(ns, _)| ns);
                let wanted = Ident::Key(format!("g:{}", canonical(&qualify(namespace, new))));
                // The scopes that link the global, by file.
                let key_of = |path: Option<&Path>| path.map(Path::to_path_buf);
                let mut linking: HashMap<Option<PathBuf>, HashSet<usize>> = HashMap::new();
                for (path, scan) in &search.scans {
                    for f in scan.found.iter().filter(|f| f.ident == search.wanted.ident) {
                        if let Some(scope) = f.scope {
                            linking.entry(path.clone()).or_default().insert(scope);
                        }
                    }
                }
                self.in_files(facts, texts, &holds, |navigation, facts, text, path| {
                    let path = path.or_else(|| key_of(self.path));
                    let scopes = linking.get(&path);
                    let range = navigation.variable_named(facts, text, new, &|named, origin| {
                        let Origin::Variable(o) = origin else {
                            return false;
                        };
                        ident_of(navigation.model, &named.referent, origin, path.as_deref())
                            .is_some_and(|(ident, _)| ident == wanted)
                            || (o.name == new && scopes.is_some_and(|s| s.contains(&o.scope)))
                    })?;
                    Some(Site {
                        path: path.filter(|p| Some(p.as_path()) != self.path),
                        range,
                    })
                })
            }
            _ => None,
        };
        found.map_or(Ok(()), |site| Err(Refusal::Taken(Some(site))))
    }

    /// Refuses a method called through a global variable that more than one
    /// place sets: plume types the variable by its own scope, and another
    /// may have put an object of another class in it.
    fn retyped(
        &self,
        facts: &Facts<'_>,
        uses: &[Use],
        texts: Option<&SummaryCache>,
    ) -> Result<(), Refusal> {
        // The receivers, by the variable's qualified name.
        let mut receivers: Vec<(String, Site)> = Vec::new();
        let holds = |raw: &str| raw.contains('$');
        self.in_files(facts, texts, &holds, |navigation, _, _, path| {
            let model = navigation.model;
            for (id, c) in model.commands.iter().enumerate() {
                let called = uses
                    .iter()
                    .any(|u| u.site.path == path && c.node.text_range().contains_range(u.name));
                if !called || model.receiver_class(id).is_none() {
                    continue;
                }
                let Some(variable) = receiver_variable(c.words.first(), c.shapes.first()) else {
                    continue;
                };
                let name = match model.scopes.get(c.scope).map(|s| &s.kind) {
                    Some(ScopeKind::Global) => format!("::{variable}"),
                    Some(ScopeKind::Namespace(ns)) if !ns.is_empty() => qualify(ns, &variable),
                    _ => continue,
                };
                receivers.push((
                    name,
                    Site {
                        path: path.clone(),
                        range: c.words[0].text_range(),
                    },
                ));
            }
            None::<()>
        });
        if receivers.is_empty() {
            return Ok(());
        }
        let mut names: Vec<&str> = receivers.iter().map(|(name, _)| name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        let mut written: HashMap<&str, usize> = HashMap::new();
        self.in_files(facts, texts, &|_| true, |navigation, _, _, _| {
            let sites = global_sites(navigation.model);
            for &name in &names {
                *written.entry(name).or_default() += sites.get(name).map_or(0, Vec::len);
            }
            None::<()>
        });
        let unproven: Vec<Site> = receivers
            .iter()
            .filter(|(name, _)| written.get(name.as_str()).is_some_and(|w| *w > 1))
            .map(|(_, site)| site.clone())
            .collect();
        if unproven.is_empty() {
            Ok(())
        } else {
            Err(Refusal::Unproven(unproven))
        }
    }

    /// Refuses a global that a namespace-level write may set, or may not:
    /// `set y 1` in a namespace sets `::y` when another file has set it
    /// already, and plume doesn't know which runs first. Both names are
    /// refused.
    fn unordered(
        &self,
        facts: &Facts<'_>,
        search: &Search,
        texts: Option<&SummaryCache>,
    ) -> Result<(), Refusal> {
        let (Family::Global, Ident::Key(key)) = (search.wanted.family, &search.wanted.ident) else {
            return Ok(());
        };
        let name = canonical(key.strip_prefix("g:").unwrap_or(key));
        let tail = &search.wanted.tail;
        let global = canonical(&qualify("::", tail));
        // Only when something sets the global.
        let set = global_sites(self.model).contains_key(&global)
            || facts
                .workspace
                .is_some_and(|(w, id)| !w.global_sites_own(id, &global).is_empty());
        if !set {
            return Ok(());
        }
        let holds = |raw: &str| raw.contains("namespace") && raw.contains(tail.as_str());
        let mut sites = Vec::new();
        self.in_files(facts, texts, &holds, |navigation, _, _, path| {
            sites.extend(
                unordered_writes(navigation.model)
                    .into_iter()
                    .filter(|(own, _)| {
                        let own = canonical(own);
                        own == name || (name == global && own.ends_with(&format!("::{tail}")))
                    })
                    .map(|(_, range)| Site {
                        path: path.clone(),
                        range,
                    }),
            );
            None::<()>
        });
        if sites.is_empty() {
            Ok(())
        } else {
            Err(Refusal::Unproven(sites))
        }
    }

    /// Refuses a new name that is already used: for a proc, a bundled
    /// command, a proc or class of that name next to a renamed one, or a
    /// command a file calls by that name (it may be the tool's).
    fn taken(
        &self,
        facts: &Facts<'_>,
        search: &Search,
        new: &str,
        texts: Option<&SummaryCache>,
    ) -> Result<(), Refusal> {
        if search.wanted.family != Family::Proc {
            return self.taken_variable(facts, search, new, texts);
        }
        if self
            .registry
            .lookup(plume_syntax::Dialect::Tcl, new)
            .is_some()
        {
            return Err(Refusal::Taken(None));
        }
        let mut qualified: Vec<String> = Vec::new();
        for (_, scan) in &search.scans {
            for f in scan
                .found
                .iter()
                .filter(|f| match (&f.ident, &search.wanted.ident) {
                    (Ident::Defs(sites), Ident::Defs(_)) => !sites.is_disjoint(&search.defs),
                    (a, b) => a == b,
                })
            {
                // A call that finds its proc in an outer namespace finds a
                // proc of the new name in its own first.
                if let Some(lookup) = &f.lookup {
                    let candidate = canonical(&qualify(lookup, new));
                    if !qualified.contains(&candidate) {
                        qualified.push(candidate);
                    }
                }
                for name in &f.names {
                    let namespace = name.rsplit_once("::").map_or("::", |(ns, _)| ns);
                    let namespace = if namespace.is_empty() {
                        "::"
                    } else {
                        namespace
                    };
                    let candidate = canonical(&qualify(namespace, new));
                    if !qualified.contains(&candidate) {
                        qualified.push(candidate);
                    }
                }
            }
        }
        for candidate in &qualified {
            if let Some(site) = self.existing(facts, candidate) {
                return Err(Refusal::Taken(Some(site)));
            }
        }
        let holds = |raw: &str| raw.contains(new) && !occurrences(raw, new, false).is_empty();
        let called = self.in_files(facts, texts, &holds, |navigation, _, text, path| {
            let range = navigation.called_as(text, new, &qualified)?;
            Some(Site { path, range })
        });
        match called {
            Some(site) => Err(Refusal::Taken(Some(site))),
            None => Ok(()),
        }
    }

    /// The word 0 of a command in this file that calls `new`, or one of
    /// the `qualified` names.
    fn called_as(&self, text: &str, new: &str, qualified: &[String]) -> Option<TextRange> {
        for occurrence in occurrences(text, new, false) {
            let command = self
                .model
                .commands
                .iter()
                .filter(|c| {
                    !c.placement.foreign
                        && c.words
                            .first()
                            .is_some_and(|w| w.text_range().contains_range(occurrence))
                })
                .min_by_key(|c| c.node.text_range().len());
            let Some(command) = command else { continue };
            let Some(literal) = command.shapes.first().and_then(WordShape::value) else {
                continue;
            };
            if literal == new
                || qualified.contains(&canonical(&qualify(&command.namespace, literal)))
            {
                return Some(command.words.first()?.text_range());
            }
        }
        None
    }

    /// Refuses a rename when a `namespace export` or `namespace import`
    /// pattern matches the old name and not the new one: tclsh reads the
    /// patterns when the import runs.
    fn patterns(
        &self,
        facts: &Facts<'_>,
        search: &Search,
        new: &str,
        texts: Option<&SummaryCache>,
    ) -> Result<(), Refusal> {
        if search.wanted.family != Family::Proc {
            return Ok(());
        }
        let old = &search.wanted.tail;
        let holds = |raw: &str| raw.contains("namespace") && raw.contains(['*', '?', '[']);
        let word = self.in_files(facts, texts, &holds, |navigation, _, _, path| {
            let range = navigation.pattern_word(old, new)?;
            Some(Site { path, range })
        });
        match word {
            Some(site) => Err(Refusal::Unproven(vec![site])),
            None => Ok(()),
        }
    }

    /// The word of a `namespace export` or `import` of this file whose
    /// glob pattern matches `old` and not `new`.
    fn pattern_word(&self, old: &str, new: &str) -> Option<TextRange> {
        for c in self.model.commands.iter().filter(|c| !c.placement.foreign) {
            let literal = |i: usize| value_at(&c.shapes, i);
            let name = c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n));
            if name != Some("namespace") || !matches!(literal(1), Some("export" | "import")) {
                continue;
            }
            for (i, word) in c.words.iter().enumerate().skip(2) {
                let Some(pattern) = literal(i).filter(|p| p.contains(['*', '?', '['])) else {
                    continue;
                };
                let pattern = tail(pattern);
                if string_match(pattern, old) && !string_match(pattern, new) {
                    return Some(word.text_range());
                }
            }
        }
        None
    }
}

impl Navigation<'_> {
    /// The name part of the word at `offset` and the name itself, when the
    /// word names a proc or a variable plume renames: what a client shows
    /// before it asks for the new name. `Ok(None)` for a word that names
    /// nothing.
    ///
    /// # Errors
    ///
    /// [`Refusal::NotRenamed`] for a word that names something else.
    pub fn prepare_rename(&self, offset: TextSize) -> Result<Option<(TextRange, String)>, Refusal> {
        self.reading(offset, |read| read.prepare_in(offset))
    }

    /// [`Navigation::prepare_rename`], by this model.
    fn prepare_in(&self, offset: TextSize) -> Result<Option<(TextRange, String)>, Refusal> {
        let facts = self.facts();
        let Some((named, origin)) = self.named_origin(&facts, offset) else {
            return Ok(None);
        };
        let wanted =
            wanted(self.model, &named.referent, &origin, self.path).ok_or(Refusal::NotRenamed)?;
        Self::renamable(&named, &wanted)?;
        let text = self.model.scopes.first().map(|s| s.body.text().to_string());
        let range = text
            .zip(self.written(&origin))
            .and_then(|(text, written)| name_range(&text, named.range, &written, &wanted.tail));
        Ok(range.map(|range| (range, wanted.tail)))
    }

    /// The edits that rename the name at `offset` to `new_name`: one for
    /// the name part of every use, in path order, then source order. No
    /// edit when the name doesn't change.
    ///
    /// # Errors
    ///
    /// A [`Refusal`] says why the name isn't renamed: the checks run in the
    /// order of its variants.
    pub fn rename(
        &self,
        offset: TextSize,
        new_name: &str,
        texts: Option<&SummaryCache>,
    ) -> Result<Vec<Edit>, Refusal> {
        self.with_target(offset, |navigation, facts, target| {
            navigation.rename_target(facts, target, new_name, texts)
        })
        .ok_or(Refusal::NotRenamed)?
    }

    /// [`Navigation::rename`] of what `target` found.
    fn rename_target(
        &self,
        facts: &Facts<'_>,
        target: (Named, Origin, Wanted),
        new_name: &str,
        texts: Option<&SummaryCache>,
    ) -> Result<Vec<Edit>, Refusal> {
        Navigation::renamable(&target.0, &target.2)?;
        Navigation::valid_name(&target.0, &target.2, new_name)?;
        if new_name == target.2.tail {
            return Ok(Vec::new());
        }
        let mut search = self
            .search(facts, target, texts)
            .ok_or(Refusal::NotRenamed)?;
        let family = (search.wanted.family == Family::Method)
            .then(|| self.method_family(facts, &search))
            .transpose()?;
        if let Some(family) = &family {
            if !renamable_method(new_name) {
                return Err(Refusal::Taken(None));
            }
            search.defs.extend(family.defs.iter().cloned());
        }
        self.outside(&search, texts)?;
        let (mut uses, mut unproven) = self.collect(facts, &search);
        for site in family.iter().flat_map(|f| &f.words) {
            // Such a word is a use, not an unproven one.
            unproven.retain(|u| u.path != site.path || !u.range.contains_range(site.range));
            uses.push(Use {
                site: site.clone(),
                name: site.range,
                kind: UseKind::Other,
                caller: None,
            });
        }
        if matches!(search.wanted.family, Family::Global | Family::Local)
            && Self::no_sites(&search.named.referent)
            && !uses
                .iter()
                .any(|u| matches!(u.kind, UseKind::Write | UseKind::Definition))
        {
            return Err(Refusal::NotSet);
        }
        if let Some(site) = self.dynamic(&search) {
            return Err(Refusal::Dynamic(site));
        }
        if !unproven.is_empty() {
            return Err(Refusal::Unproven(unproven));
        }
        self.unordered(facts, &search, texts)?;
        match &family {
            Some(family) => {
                if let Some(site) = self.method_taken(facts, family, new_name, texts) {
                    return Err(Refusal::Taken(Some(site)));
                }
            }
            None => self.taken(facts, &search, new_name, texts)?,
        }
        self.patterns(facts, &search, new_name, texts)?;
        if family.is_some() {
            self.retyped(facts, &uses, texts)?;
        }
        let mut edits: Vec<Edit> = uses
            .iter()
            .map(|u| Edit {
                path: u.site.path.clone(),
                range: u.name,
            })
            .collect();
        edits.sort_by(|a, b| (&a.path, a.range.start()).cmp(&(&b.path, b.range.start())));
        edits.dedup();
        Ok(edits)
    }
}
