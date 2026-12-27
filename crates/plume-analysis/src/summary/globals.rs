//! The global variables a file defines, and where.

use super::{GlobalFacts, base_name, qualified, role};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use plume_signatures::{ArgType, Level, Registry, Role, VarAccess, is_level, level};
use plume_syntax::{
    Dialect, SyntaxElement, SyntaxKind, TextRange, TextSize, WordShape, split_list,
};

use crate::bind::Binder;
use crate::model::{Command, CommandId, FileModel, ScopeKind, VarEvent, VarEventKind, value_at};
use crate::names::qualify;

/// Whether the level word of an `upvar` or `uplevel` names the global
/// frame (`#0`).
pub(super) fn names_global_frame(shapes: &[WordShape]) -> bool {
    value_at(shapes, 1).and_then(level) == Some(Level::Absolute(0))
}

/// The global facts of the file, and the global names something links or
/// writes outside the top level's own events (`global`, `upvar #0`, a proc's
/// `variable`, qualified writes).
///
/// What a proc may define in its caller's frame, which may be the global
/// one, counts as defined in a namespace plume can't name (`?::n`), but
/// isn't linked: the literal names an `upvar` with another level than `#0`
/// links, and what a script that runs in a frame plume can't see (`uplevel
/// 1 {…}`) defines.
pub(super) fn globals(model: &FileModel, registry: &Registry) -> (GlobalFacts, BTreeSet<String>) {
    let mut g = GlobalFacts::default();
    let mut linked = BTreeSet::new();
    event_definitions(model, &mut g);
    g.dynamic = model
        .scopes
        .iter()
        .any(|s| s.dynamic_writes && matches!(s.kind, ScopeKind::Global | ScopeKind::Namespace(_)));
    for c in model.commands.iter().filter(|c| !c.placement.foreign) {
        for name in command_globals(model, c, &mut g) {
            g.defined.insert(name.clone());
            linked.insert(name);
        }
    }
    possible_globals(model, registry, &mut g, &mut linked);
    g.linked.clone_from(&linked);
    event_reads(model, &mut g);
    qualified_reads(model, &mut g);
    (g, linked)
}

/// Whether an event of this kind defines its variable.
fn is_definer(kind: VarEventKind) -> bool {
    matches!(
        kind,
        VarEventKind::Write { .. }
            | VarEventKind::Link
            | VarEventKind::PossibleWrite
            | VarEventKind::Exists
    )
}

/// Whether `e` is a child interpreter's: its variables are not this
/// interpreter's.
fn is_foreign(model: &FileModel, e: &VarEvent) -> bool {
    model
        .commands
        .get(e.command)
        .is_some_and(|c| c.placement.foreign)
}

/// What the events of the global, namespace and opaque scopes define.
fn event_definitions(model: &FileModel, g: &mut GlobalFacts) {
    for e in model
        .events
        .iter()
        .filter(|e| is_definer(e.kind) && !is_foreign(model, e))
    {
        match model.scopes.get(e.scope).map(|s| &s.kind) {
            Some(ScopeKind::Global) => {
                g.defined.insert(format!("::{}", e.name));
            }
            Some(ScopeKind::Namespace(ns)) => {
                g.defined.insert(qualified(ns, &e.name));
            }
            Some(ScopeKind::Opaque) => {
                g.defined.insert(qualified("", &e.name));
            }
            _ => {}
        }
    }
}

/// The global names `c` links or writes, which are the caller's to record.
/// What it defines without linking, and whether it may define any name, go
/// straight into `g`.
fn command_globals(model: &FileModel, c: &Command, g: &mut GlobalFacts) -> Vec<String> {
    let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
    let mut names: Vec<String> = Vec::new();
    match path.as_slice() {
        ["global"] => {
            for i in 1..c.words.len() {
                match value_at(&c.shapes, i) {
                    Some(name) => names.push(qualified("::", name)),
                    None => g.dynamic = true,
                }
            }
        }
        ["upvar"] if names_global_frame(&c.shapes) => {
            for i in 2..c.words.len() {
                match value_at(&c.shapes, i) {
                    // The other variable, then the local one.
                    Some(name) if i % 2 == 0 => names.push(qualified("::", name)),
                    Some(_) => {}
                    None => g.dynamic = true,
                }
            }
        }
        // `upvar ?level? other local ...`: a level is there when the
        // word looks like one or the words are odd in number.
        ["upvar"] => {
            let leveled =
                value_at(&c.shapes, 1).is_some_and(is_level) || c.words.len().is_multiple_of(2);
            let first = if leveled { 2 } else { 1 };
            for i in (first..c.words.len()).step_by(2) {
                if let Some(name) = value_at(&c.shapes, i) {
                    g.defined.insert(qualified("", name));
                }
            }
        }
        ["uplevel"] if names_global_frame(&c.shapes) => {
            if c.words.len() != 3 || value_at(&c.shapes, 2).is_none() {
                g.dynamic = true;
            }
        }
        // `interp eval {} WORD` is `uplevel #0 WORD`; a computed path
        // may name this interpreter too.
        ["interp", "eval"] => match value_at(&c.shapes, 2) {
            Some("") if c.words.len() == 4 && value_at(&c.shapes, 3).is_some() => {}
            Some(path) if !path.is_empty() => {}
            _ => g.dynamic = true,
        },
        ["variable"]
            if matches!(
                model.scopes.get(c.scope).map(|s| &s.kind),
                Some(ScopeKind::Proc(_))
            ) =>
        {
            for i in 1..c.words.len() {
                if matches!(role(c, i), Some(Role::Arg(ArgType::Var(_))))
                    && let Some(name) = value_at(&c.shapes, i)
                {
                    names.push(qualified(&c.namespace, name));
                }
            }
        }
        _ => {}
    }
    if path.first() != Some(&"global")
        && let Some(binding) = &c.binding
    {
        names.extend(qualified_writes(&c.shapes, &c.namespace, &binding.roles));
    }
    names
}

/// What a file has set and declared by where a namespace-level write of an
/// unqualified name comes: it writes the global of that name when the
/// namespace has no variable of its own (tclsh 8.6).
#[derive(Default)]
struct Known<'m> {
    /// Where each global is first set for sure: by a command of the top
    /// level that always runs.
    set: HashMap<&'m str, TextSize>,
    /// Where each namespace variable is first declared by `variable`, or
    /// written by its qualified name.
    declared: HashMap<String, TextSize>,
}

impl<'m> Known<'m> {
    fn of(model: &'m FileModel) -> Known<'m> {
        let mut known = Known::default();
        let at_top = |c: &Command| {
            !c.conditional
                && matches!(
                    model.scopes.get(c.scope).map(|s| &s.kind),
                    Some(ScopeKind::Global)
                )
        };
        for c in model.commands.iter().filter(|c| !c.placement.foreign) {
            let Some(binding) = &c.binding else { continue };
            let declares =
                c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n)) == Some("variable");
            for (i, r) in binding.roles.iter().enumerate() {
                let (Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r))) = r else {
                    continue;
                };
                let sets = matches!(r.access, VarAccess::Write | VarAccess::ReadWrite);
                let Some(word) = value_at(&c.shapes, i).map(base_name) else {
                    continue;
                };
                let start = c.words[i].text_range().start();
                let global = word.strip_prefix("::").unwrap_or(word);
                if sets && at_top(c) && !global.contains("::") {
                    known.see_set(global, start);
                }
                if (declares && !c.namespace.is_empty()) || (sets && word.contains("::")) {
                    let name = qualify(&c.namespace, word);
                    let at = known.declared.entry(name).or_insert(start);
                    *at = (*at).min(start);
                }
            }
        }
        // `foreach` and its like set the names of a list.
        for e in &model.events {
            if matches!(e.kind, VarEventKind::Write { .. })
                && model.commands.get(e.command).is_some_and(at_top)
                && !e.range.is_empty()
            {
                known.see_set(&e.name, e.range.start());
            }
        }
        // One the top level unsets may be gone again.
        for c in model.commands.iter().filter(|c| !c.placement.foreign) {
            let top = matches!(
                model.scopes.get(c.scope).map(|s| &s.kind),
                Some(ScopeKind::Global)
            );
            if top && c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n)) == Some("unset")
            {
                for i in 1..c.shapes.len() {
                    if let Some(name) = value_at(&c.shapes, i) {
                        known.set.remove(name.strip_prefix("::").unwrap_or(name));
                    }
                }
            }
        }
        known
    }

    fn see_set(&mut self, name: &'m str, start: TextSize) {
        let at = self.set.entry(name).or_insert(start);
        *at = (*at).min(start);
    }

    /// The variable a write of the unqualified `name` at `at` in namespace
    /// `ns` sets.
    fn written(&self, ns: &str, name: &str, at: TextSize) -> String {
        let own = qualify(ns, name);
        let declared = self.declared.get(&own).is_some_and(|d| *d < at);
        if !declared && self.set.get(name).is_some_and(|s| *s < at) {
            qualify("::", name)
        } else {
            own
        }
    }
}

/// The namespace-level writes of a file that set a global or a namespace
/// variable by an order the file doesn't show: the file declares none and
/// never sets the global. By the namespace variable's name.
pub(crate) fn unordered_writes(model: &FileModel) -> Vec<(String, TextRange)> {
    let known = Known::of(model);
    model
        .events
        .iter()
        .filter(|e| {
            matches!(e.kind, VarEventKind::Write { .. })
                && !e.range.is_empty()
                && !known.set.contains_key(e.name.as_str())
        })
        .filter_map(|e| {
            let c = model
                .commands
                .get(e.command)
                .filter(|c| !c.placement.foreign)?;
            let ScopeKind::Namespace(ns) = &model.scopes.get(e.scope)?.kind else {
                return None;
            };
            // `variable y 1` is a write that declares.
            let declares =
                c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n)) == Some("variable");
            let own = qualify(ns, &e.name);
            let has_own = known
                .declared
                .get(&own)
                .is_some_and(|d| *d < e.range.start());
            (!ns.is_empty() && ns != "::" && !declares && !has_own).then_some((own, e.range))
        })
        .collect()
}

/// The reads of global variables that nothing here defines: at the top level,
/// of `v` or `::v`; in a namespace body, of `v` (Tcl falls back to the global
/// when the namespace has no `v`) or `::v`; anywhere else, of `::v`.
fn event_reads(model: &FileModel, g: &mut GlobalFacts) {
    let mut defined_in: HashMap<usize, BTreeSet<&str>> = HashMap::new();
    for e in model
        .events
        .iter()
        .filter(|e| is_definer(e.kind) && !is_foreign(model, e))
    {
        defined_in
            .entry(e.scope)
            .or_default()
            .insert(base_name(&e.name));
    }
    for e in &model.events {
        let Some(scope) = model.scopes.get(e.scope) else {
            continue;
        };
        let start = e.range.start();
        let name = base_name(&e.name);
        if e.kind != VarEventKind::Read
            || is_foreign(model, e)
            || defined_in
                .get(&e.scope)
                .is_some_and(|names| names.contains(name))
            || scope
                .guarded
                .iter()
                .any(|g| g.range.start() <= start && start < g.range.end())
        {
            continue;
        }
        let global = match (name.strip_prefix("::"), &scope.kind) {
            (Some(tail), _) => tail,
            (None, ScopeKind::Global) => name,
            (None, ScopeKind::Namespace(ns))
                if ns.is_empty() || !g.defined.contains(&qualified(ns, name)) =>
            {
                name
            }
            _ => continue,
        };
        if global.is_empty() || global.contains("::") || g.defined.contains(&format!("::{global}"))
        {
            continue;
        }
        g.env_reads.insert(global.to_owned());
    }
}

/// The global variables `$::v` substitutions read: they make no event,
/// wherever they are.
fn qualified_reads(model: &FileModel, g: &mut GlobalFacts) {
    for c in model.commands.iter().filter(|c| !c.placement.foreign) {
        for node in c.node.descendants() {
            if node.kind() != SyntaxKind::VAR_SUBST
                || node
                    .ancestors()
                    .find(|a| a.kind() == SyntaxKind::COMMAND)
                    .is_none_or(|a| a != c.node)
            {
                continue;
            }
            let Some(token) = node
                .children_with_tokens()
                .filter_map(SyntaxElement::into_token)
                .find(|t| t.kind() == SyntaxKind::VAR_NAME)
            else {
                continue;
            };
            let Some(global) = base_name(token.text()).strip_prefix("::") else {
                continue;
            };
            if !global.is_empty()
                && !global.contains("::")
                && !g.defined.contains(&format!("::{global}"))
            {
                g.env_reads.insert(global.to_owned());
            }
        }
    }
}

/// What the commands of possible scripts may define that the events of
/// their holder's scope don't show: the globals they name or link, and the
/// variables they write by a qualified name.
fn possible_globals(
    model: &FileModel,
    registry: &Registry,
    g: &mut GlobalFacts,
    linked: &mut BTreeSet<String>,
) {
    for c in &model.possible_commands {
        let Some(holder) = model
            .commands
            .get(c.holder)
            .filter(|h| !h.placement.foreign)
        else {
            continue;
        };
        if c.path.is_empty() {
            continue;
        }
        let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
        let mut names: Vec<String> = Vec::new();
        match path.as_slice() {
            ["global"] => {
                for i in 1..c.shapes.len() {
                    match value_at(&c.shapes, i) {
                        Some(name) => names.push(qualified("::", name)),
                        None => g.dynamic = true,
                    }
                }
            }
            // It may be in a `namespace eval` of the script.
            ["variable"] => {
                for i in (1..c.shapes.len()).step_by(2) {
                    if let Some(name) = value_at(&c.shapes, i) {
                        names.push(qualified("", name));
                    }
                }
            }
            ["upvar"] => {
                let global = names_global_frame(&c.shapes);
                let first = 1 + c.shapes.len().saturating_sub(1) % 2;
                for i in (first..c.shapes.len()).step_by(2) {
                    match value_at(&c.shapes, i) {
                        Some(name) if global => names.push(qualified("::", name)),
                        Some(name) => {
                            g.defined.insert(qualified("", name));
                        }
                        None => g.dynamic |= global,
                    }
                }
            }
            // The events of the script it runs are the holder's.
            ["uplevel"] if names_global_frame(&c.shapes) => g.dynamic = true,
            _ => {}
        }
        if path != ["global"]
            && let Some(binding) = registry.bind(Dialect::Tcl, &c.shapes)
        {
            names.extend(qualified_writes(
                &c.shapes,
                &holder.namespace,
                &binding.roles,
            ));
        }
        for name in names {
            g.defined.insert(name.clone());
            linked.insert(name);
        }
    }
}

/// The qualified names of the literal `Var`/`VarList` words, of a command
/// in `namespace` bound with `roles`, that may create or change their
/// variable and contain `::`.
fn qualified_writes(shapes: &[WordShape], namespace: &str, roles: &[Role]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, r) in roles.iter().enumerate() {
        let Some(word) = value_at(shapes, i) else {
            continue;
        };
        let names = match r {
            Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r))
                if matches!(r.access, VarAccess::Write | VarAccess::ReadWrite)
                    || (r.access == VarAccess::Name && r.creates) =>
            {
                vec![word.to_owned()]
            }
            Role::Arg(ArgType::VarList(_)) | Role::OptionValue(ArgType::VarList(_)) => {
                split_list(word).unwrap_or_default()
            }
            _ => continue,
        };
        out.extend(
            names
                .iter()
                .filter(|n| n.contains("::"))
                .map(|n| qualified(namespace, n)),
        );
    }
    out
}

/// The places the file sets each global and namespace variable, by
/// qualified name (`::a`, `::ns::v`), in source order: the words, or list
/// elements, that write or declare it.
///
/// They are writes at the top level and in a callback or `uplevel #0`
/// script there; writes and `variable` declarations in a `namespace eval`
/// body, under `<ns>::n`; writes by a qualified name anywhere; writes in a
/// proc through a link whose target is known; and the `set` of a script
/// that may be data. Not the write at the end of an `if`, not a possible
/// write of a bare word, not `global x` itself, and nothing of a child
/// interpreter.
pub(crate) fn global_sites(model: &FileModel) -> BTreeMap<String, Vec<TextRange>> {
    let binder = Binder::new(model);
    let known = Known::of(model);
    let mut sites: BTreeMap<String, Vec<TextRange>> = BTreeMap::new();
    for e in &model.events {
        let Some(c) = model.commands.get(e.command) else {
            continue;
        };
        if c.placement.foreign || e.range.is_empty() {
            continue;
        }
        let sets = matches!(e.kind, VarEventKind::Write { .. })
            || (e.kind == VarEventKind::PossibleWrite && !e.guessed);
        let declares = e.kind == VarEventKind::Link
            && c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n)) == Some("variable");
        let name = match model.scopes.get(e.scope).map(|s| &s.kind) {
            Some(ScopeKind::Global) if sets => Some(format!("::{}", e.name)),
            Some(ScopeKind::Namespace(ns)) if !ns.is_empty() && (sets || declares) => {
                // `variable ::a::b` declares the name it writes.
                match i_literal(c, e.range) {
                    Some(word) if word.contains("::") => Some(qualify(ns, base_name(word))),
                    _ if declares => Some(qualify(ns, &e.name)),
                    _ => Some(known.written(ns, &e.name, e.range.start())),
                }
            }
            Some(ScopeKind::Proc(_) | ScopeKind::Method { .. } | ScopeKind::Lambda) if sets => {
                binder.linked_target(e).and_then(|link| link.target.clone())
            }
            _ => None,
        };
        if let Some(name) = name {
            sites.entry(name).or_default().push(e.range);
        }
    }
    // A name with `::` makes no event.
    for c in model.commands.iter().filter(|c| !c.placement.foreign) {
        let Some(binding) = &c.binding else { continue };
        let name = c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n));
        if matches!(name, Some("global" | "upvar"))
            || value_at(&c.shapes, 1) == Some("upvar") && name == Some("namespace")
        {
            continue;
        }
        for (i, r) in binding.roles.iter().enumerate() {
            let (Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r))) = r else {
                continue;
            };
            if !(matches!(r.access, VarAccess::Write | VarAccess::ReadWrite)
                || (r.access == VarAccess::Name && r.creates))
            {
                continue;
            }
            let Some(word) = value_at(&c.shapes, i)
                .map(base_name)
                .filter(|w| w.contains("::"))
            else {
                continue;
            };
            if !word.starts_with("::") && c.namespace.is_empty() {
                continue;
            }
            sites
                .entry(qualify(&c.namespace, word))
                .or_default()
                .push(c.words[i].text_range());
        }
    }
    for ranges in sites.values_mut() {
        ranges.sort_by_key(|r| (r.start(), r.end()));
        ranges.dedup();
    }
    sites
}

/// The literal of the word of `c` at `range`.
fn i_literal(c: &Command, range: TextRange) -> Option<&str> {
    let i = c.words.iter().position(|w| w.text_range() == range)?;
    value_at(&c.shapes, i)
}

/// Where `$dir` stops being known because of a write of `dir` by command
/// `id`: the start of its outermost enclosing command, so a
/// loop or `if` around the write ends it there; the start of the file when
/// the write may run at another time (a callback, a proc that links `dir`).
pub(super) fn write_start(model: &FileModel, id: CommandId) -> TextSize {
    let c = &model.commands[id];
    if c.scope != 0 || !model.runs_at_load(id) {
        return TextSize::from(0);
    }
    let outer = c.chain.first().map_or(c, |&o| &model.commands[o]);
    outer.node.text_range().start()
}
