//! `missing-dollar`: in a proc, method or lambda body, a bare word names a
//! variable where the command takes a value no one writes as a literal name
//! (`llength l`, `incr i n`).

use std::collections::{HashMap, HashSet};

use plume_analysis::{Command, ScopeId, Target, VarEvent, VarEventKind, is_identifier};
use plume_signatures::{BindStatus, Role};
use plume_syntax::{SyntaxKind, TextRange};

use crate::context::Ctx;
use crate::{Applicability, Edit, Fix, Severity};

const RULE: &str = "missing-dollar";

/// Which `Arg` word of a command is a value position.
enum Position {
    /// The `n`th (from 0).
    Nth(usize),
    Last,
}

/// The value position of the command at `path`, if it has one.
fn position(path: &[&str]) -> Option<Position> {
    match path {
        // `lsearch`'s list is its first argument after the options.
        ["llength" | "lindex" | "lrange" | "lreverse" | "join" | "lsearch"]
        | ["string", "length"]
        | ["dict", "get" | "size" | "keys" | "values" | "exists"] => Some(Position::Nth(0)),
        ["lsort"] => Some(Position::Last),
        ["incr"] => Some(Position::Nth(1)),
        _ => None,
    }
}

/// The writes, links and parameters of each variable, by scope and name.
type Definers<'m> = HashMap<(ScopeId, &'m str), Vec<&'m VarEvent>>;

pub(crate) fn run(cx: &mut Ctx) {
    for range in findings(cx) {
        let name = &cx.text[range];
        let fix = Fix {
            message: "Add \"$\"".to_owned(),
            applicability: Applicability::Unsafe,
            edits: vec![Edit {
                range: TextRange::empty(range.start()),
                replacement: "$".to_owned(),
            }],
        };
        cx.report(
            RULE,
            range,
            format!("\"{name}\" is a variable; did you mean \"${name}\"?"),
            Some(fix),
        );
    }
}

/// The words that this rule reports, when it is on. `command-args` leaves
/// them to it: `incr i n` is one mistake.
pub(super) fn reported(cx: &Ctx) -> HashSet<TextRange> {
    if cx.options.rules.reports(RULE, Severity::Warning) {
        findings(cx).into_iter().collect()
    } else {
        HashSet::new()
    }
}

fn findings(cx: &Ctx) -> Vec<TextRange> {
    let model = cx.model;
    let mut definers: Definers = HashMap::new();
    for e in &model.events {
        if matches!(
            e.kind,
            VarEventKind::Write { .. } | VarEventKind::Param | VarEventKind::Link
        ) {
            definers
                .entry((e.scope, e.name.as_str()))
                .or_default()
                .push(e);
        }
    }
    model
        .commands
        .iter()
        .filter_map(|command| finding(cx, &definers, command))
        .collect()
}

/// The word of `command` that names a variable at its value position.
fn finding(cx: &Ctx, definers: &Definers, command: &Command) -> Option<TextRange> {
    let model = cx.model;
    if !model.is_proc_like(command.scope) || command.target != Target::Signature {
        return None;
    }
    let binding = command
        .binding
        .as_ref()
        .filter(|b| b.status == BindStatus::Complete)?;
    let path: Vec<&str> = command.path.iter().map(String::as_str).collect();
    let position = position(&path)?;
    let mut args = binding
        .roles
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, Role::Arg(_)))
        .map(|(i, _)| i);
    let i = match position {
        Position::Nth(n) => args.nth(n),
        Position::Last => args.next_back(),
    }?;
    let (word, shape) = (command.words.get(i)?, command.shapes.get(i)?);
    if word.kind() != SyntaxKind::BARE_WORD || shape.expanded {
        return None;
    }
    let name = shape.literal.as_deref().filter(|l| is_identifier(l))?;
    let range = word.text_range();
    defined_before(definers, command, name, range).then_some(range)
}

/// Whether something in `command`'s scope before `range` writes, links or
/// binds `name` as a parameter. A command around `command` (or `command`
/// itself) runs its writes after its words.
fn defined_before(definers: &Definers, command: &Command, name: &str, range: TextRange) -> bool {
    definers
        .get(&(command.scope, name))
        .into_iter()
        .flatten()
        .any(|e| e.range.end() <= range.start() && !command.chain.contains(&e.command))
}
