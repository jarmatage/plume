//! The reads whose name is a slip of the keyboard away from a variable that
//! the same scope sets (`unknown-variable`'s warnings).
//!
//! A script that a tool runs, or that has a computed `source`, may read any
//! variable that something plume can't see sets, and so may a proc that runs
//! `eval $s` or calls one that sets variables of its caller: none of their
//! reads is certain to fail. A finding needs a name that nobody can have meant: one
//! that is nowhere else, next to a name that the file sets.

use std::collections::{BTreeMap, HashMap};

use plume_analysis::{CommandId, VarEvent, VarEventKind, VarShape};
use plume_syntax::TextSize;

use super::flow::Flow;
use super::near_miss::{MAX_NAME, is_name_char, misspelled_name, misspelled_part};
use crate::context::{Claim, Ctx, ScopeNames};

/// The variable that is set before `read`, and that `read` misspells: one of
/// `near`, which `sets` makes at its first use. Both names are without their
/// `::`.
pub(super) fn meant<'n>(
    cx: &Ctx<'n>,
    near: &mut Option<Near<'n>>,
    sets: impl FnOnce() -> Near<'n>,
    read: &VarEvent,
) -> Option<&'n str> {
    let name = plain(&read.name);
    if name.len() > MAX_NAME
        || !name.chars().all(is_name_char)
        || !cx.worth_finding(&Claim::MisspelledVariable(read))
        || !cx.names().once(name)
    {
        return None;
    }
    // Another file may set any global, so that two short words may be two names
    // (`::date` and `::data`).
    let global = read.name.starts_with("::");
    let near = near.get_or_insert_with(sets);
    let (meant, part) = near
        .candidates(name)
        .filter(|set| !global || misspelled_part(name, set.name).is_some())
        .filter(|set| set.above(cx, read))
        .find_map(|set| Some((set.name, misspelled_name(name, set.name)?)))?;
    cx.names().only_mention(name, part).then_some(meant)
}

/// Whether an event of this shape has to do with an array.
fn array(shape: VarShape) -> bool {
    matches!(shape, VarShape::Element | VarShape::Array)
}

/// A variable that a scope sets.
#[derive(Debug, Clone, Copy)]
struct Set<'n> {
    name: &'n str,
    /// Where it is first set as a scalar, or in a way that fits both.
    scalar: Option<(TextSize, CommandId)>,
    /// Where it is first set as an array, or in a way that fits both.
    array: Option<(TextSize, CommandId)>,
}

impl<'n> Set<'n> {
    /// The variable `name` with these events, if one of them sets it.
    fn of(cx: &Ctx, name: &'n str, events: &[&VarEvent]) -> Option<Set<'n>> {
        // The events are in source order.
        let first = |other: VarShape| {
            events
                .iter()
                .find(|e| {
                    cx.sets(e) && (e.shape == VarShape::Neutral || array(e.shape) == array(other))
                })
                .map(|e| (e.range.start(), e.command))
        };
        let set = Set {
            name,
            scalar: first(VarShape::Scalar),
            array: first(VarShape::Array),
        };
        (set.scalar.is_some() || set.array.is_some()).then_some(set)
    }

    /// Whether it is set above `read`, with the shape that `read` reads. The
    /// command that sets it to what is read doesn't count: `set lib_file
    /// $libfile` gives a tool's variable another name.
    fn above(&self, cx: &Ctx, read: &VarEvent) -> bool {
        let set = if array(read.shape) {
            self.array
        } else {
            self.scalar
        };
        let start = read.range.start();
        set.is_some_and(|(at, by)| {
            let chain = cx.model.commands.get(read.command).map(|c| &c.chain);
            // A body may be called at any time after a global is set.
            let global = read.name.starts_with("::");
            (at < start || (global && cx.model.is_proc_like(read.scope)))
                && (chain.is_none_or(|chain| !chain.contains(&by))
                    || Flow { model: cx.model }.runs_script_at(by, start))
        })
    }
}

/// The name of a global without its `::`, and any other name as it is.
pub(super) fn plain(name: &str) -> &str {
    name.strip_prefix("::").unwrap_or(name)
}

/// What a scope sets, by what is left of each name without one of its
/// characters: two names that one slip tells apart share such a rest, or
/// one is the other's.
pub(super) struct Near<'n> {
    by_rest: HashMap<String, Vec<Set<'n>>>,
}

impl<'n> Near<'n> {
    /// What the scope of `names` sets.
    pub(super) fn of_scope(cx: &Ctx, names: &ScopeNames<'n>) -> Near<'n> {
        let names = names.names.iter();
        Near::new(cx, names.map(|(&name, v)| (name, v.events.as_slice())))
    }

    /// The globals that the file sets: `set x` in global code, `set ::x`
    /// anywhere.
    pub(super) fn of_globals(cx: &Ctx<'n>) -> Near<'n> {
        let mut globals: BTreeMap<&str, Vec<&VarEvent>> = BTreeMap::new();
        // Global code of a file sourced in a proc sets the proc's variables.
        if !cx.sourced_in_proc() {
            for (&name, variable) in &cx.scopes()[0].names {
                globals.insert(name, variable.events.clone());
            }
        }
        for event in &cx.model.qualified_events {
            if matches!(event.kind, VarEventKind::Write { .. }) {
                globals.entry(plain(&event.name)).or_default().push(event);
            }
        }
        for events in globals.values_mut() {
            events.sort_by_key(|e| e.range.start());
        }
        Near::new(cx, globals.iter().map(|(&name, e)| (name, e.as_slice())))
    }

    /// The variables that `events`, each name's in source order, set.
    fn new<'e>(cx: &Ctx, events: impl Iterator<Item = (&'n str, &'e [&'n VarEvent])>) -> Near<'n>
    where
        'n: 'e,
    {
        let mut by_rest: HashMap<String, Vec<_>> = HashMap::new();
        for (name, events) in events {
            if name.len() > MAX_NAME {
                continue;
            }
            if let Some(set) = Set::of(cx, name, events) {
                for rest in rests(name) {
                    by_rest.entry(rest).or_default().push(set);
                }
            }
        }
        Near { by_rest }
    }

    fn candidates(&self, name: &str) -> impl Iterator<Item = &Set<'n>> {
        rests(name)
            .into_iter()
            .filter_map(|rest| self.by_rest.get(&rest))
            .flatten()
    }
}

/// `name`, and `name` without each of its characters.
fn rests(name: &str) -> Vec<String> {
    let mut rests = vec![name.to_owned()];
    for (at, c) in name.char_indices() {
        let rest = format!("{}{}", &name[..at], &name[at + c.len_utf8()..]);
        // One of a run of the same letters gives the same rest.
        if rests.last() != Some(&rest) {
            rests.push(rest);
        }
    }
    rests
}
