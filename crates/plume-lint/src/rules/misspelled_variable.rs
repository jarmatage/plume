//! The reads whose name is a slip of the keyboard away from a variable that
//! the same scope sets (`unknown-variable`'s warnings).
//!
//! A script that a tool runs, or that has a computed `source`, may read any
//! variable that something plume can't see sets, and so may a proc that runs
//! `eval $s` or calls one that sets variables of its caller: none of their
//! reads is certain to fail. A finding needs a name that nobody can have meant: one
//! that is nowhere else, next to a name that the file sets.

use std::collections::HashMap;

use plume_analysis::{CommandId, VarEvent, VarEventKind, VarShape};
use plume_syntax::TextSize;

use super::flow::Flow;
use super::near_miss::{MAX_NAME, is_name_char, misspelled_name};
use super::var_names::ScopeNames;
use crate::context::Ctx;

/// The variable that is set in the scope of `names` before `read`,
/// and that `read` misspells. `near` holds what the scope sets.
pub(super) fn meant<'n>(
    cx: &Ctx,
    names: &ScopeNames<'n>,
    near: &mut Option<Near<'n>>,
    read: &VarEvent,
) -> Option<&'n str> {
    let name = read.name.as_str();
    if read.guessed
        // Each event is a mention.
        || names.events(name).len() > 1
        || name.len() > MAX_NAME
        || !name.chars().all(is_name_char)
        || if cx.model.is_proc_like(names.scope) {
            cx.context.may_be_set_in_callers(name)
        } else {
            // The file's variables are those of a proc body.
            cx.context.sourced_in_proc
        }
        || cx.context.global_named_elsewhere(name)
        || in_dict_with(cx, read)
    {
        return None;
    }
    let near = near.get_or_insert_with(|| Near::new(cx, names));
    let (meant, part) = near
        .candidates(name)
        .filter(|set| set.above(cx, read))
        .find_map(|set| Some((set.name, misspelled_name(name, set.name)?)))?;
    cx.names().only_mention(name, part).then_some(meant)
}

/// Whether `read` is in the body of a `dict with`, where every key of the
/// dictionary is a variable, and most are read once.
fn in_dict_with(cx: &Ctx, read: &VarEvent) -> bool {
    let commands = &cx.model.commands;
    commands.get(read.command).is_some_and(|c| {
        c.chain
            .iter()
            .any(|&c| commands[c].path == ["dict", "with"])
    })
}

/// Whether `event` gives its variable a value under a name written out, in
/// this interpreter. In a body a parameter and any link do too: the body
/// means the variable, whether or not it is set by then.
pub(super) fn sets(cx: &Ctx, event: &VarEvent) -> bool {
    let Some(command) = cx.model.commands.get(event.command) else {
        return false;
    };
    let written = !event.guessed && !event.range.is_empty() && !command.placement.foreign;
    // `variable name value`, whose event is a link.
    let declares = || {
        let word = command
            .words
            .iter()
            .position(|w| w.text_range() == event.range);
        command.path == ["variable"] && word.is_some_and(|i| i + 1 < command.words.len())
    };
    written
        && match event.kind {
            VarEventKind::Write { .. } | VarEventKind::Param => true,
            VarEventKind::Link => cx.model.is_proc_like(event.scope) || declares(),
            _ => false,
        }
}

/// Whether an event of this shape has to do with an array.
pub(super) fn array(shape: VarShape) -> bool {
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
                    sets(cx, e) && (e.shape == VarShape::Neutral || array(e.shape) == array(other))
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
            at < start
                && (chain.is_none_or(|chain| !chain.contains(&by))
                    || Flow { model: cx.model }.runs_script_at(by, start))
        })
    }
}

/// What a scope sets, by what is left of each name without one of its
/// characters: two names that one slip tells apart share such a rest, or
/// one is the other's.
pub(super) struct Near<'n> {
    by_rest: HashMap<String, Vec<Set<'n>>>,
}

impl<'n> Near<'n> {
    fn new(cx: &Ctx, names: &ScopeNames<'n>) -> Near<'n> {
        let mut by_rest: HashMap<String, Vec<_>> = HashMap::new();
        for (&name, events) in &names.names {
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
