//! What the word at an offset is.

use std::collections::HashMap;

use super::{Hit, Navigation, Occurrence};

use plume_signatures::{ArgType, Role};
use plume_syntax::{
    Dialect, SyntaxKind, SyntaxNode, TextRange, TextSize, WordShape, command_words, word_shape,
};

use crate::bind::{base, subst_name};
use crate::model::{Command, VarEventKind, value_at};
use crate::vars::{keyed_base, var_list_names};

/// The words of a command, in the file or in a script that may be data.
struct Words<'w> {
    /// The command whose scope and namespace the words are in.
    command: &'w Command,
    nodes: &'w [SyntaxNode],
    shapes: &'w [WordShape],
    /// What moves the words' ranges into the file's text.
    shift: TextSize,
}

impl Navigation<'_> {
    /// The word at `offset` and its range: the innermost command's, and a
    /// word that the offset is inside of before one it only touches.
    pub(super) fn hit(&self, offset: TextSize) -> Option<(Hit, TextRange)> {
        let on = |range: TextRange| range.start() <= offset && offset <= range.end();
        let mut best: Option<(TextSize, usize, usize)> = None;
        for (id, c) in self.model.commands.iter().enumerate() {
            let size = c.node.text_range().len();
            if best.is_some_and(|(best_size, _, _)| best_size <= size) {
                continue;
            }
            if let Some(word) = c.words.iter().position(|w| on(w.text_range())) {
                best = Some((size, id, word));
            }
        }
        let in_script = self.in_script(offset);
        match (best, in_script) {
            (Some((size, command, word)), found) => {
                // A command inside a possible script is inside a word of
                // a model command: the smaller of the two is the hit.
                if let Some((script_size, hit, range)) = found
                    && script_size < size
                {
                    return Some((hit, range));
                }
                let range = self.model.commands[command].words[word].text_range();
                Some((Hit::Word { command, word }, range))
            }
            (None, found) => found.map(|(_, hit, range)| (hit, range)),
        }
    }

    /// The command of a possible script whose word 0 is at `offset`, with
    /// the size of its command and the namespace of the command that holds
    /// the script.
    fn in_script(&self, offset: TextSize) -> Option<(TextSize, Hit, TextRange)> {
        let mut best: Option<(TextSize, Hit, TextRange)> = None;
        for script in &self.model.possible_scripts {
            let Some(local) = offset.checked_sub(script.offset) else {
                continue;
            };
            if local > script.node.text_range().end() {
                continue;
            }
            for node in script.node.descendants() {
                if node.kind() != SyntaxKind::COMMAND {
                    continue;
                }
                let size = node.text_range().len();
                if best.as_ref().is_some_and(|(s, _, _)| *s <= size) {
                    continue;
                }
                let words = command_words(&node);
                let Some(first) = words.first() else { continue };
                let word = first.text_range();
                if !(word.start() <= local && local <= word.end()) {
                    continue;
                }
                let shape = word_shape(first);
                let (false, Some(name)) = (shape.expanded, shape.literal) else {
                    continue;
                };
                let namespace = self.holder_namespace(script.offset);
                let holder = self.holder_id(script.offset);
                let hit = Hit::Script {
                    name,
                    namespace,
                    holder,
                };
                best = Some((size, hit, word + script.offset));
            }
        }
        best
    }

    /// The innermost command of the model that holds the script starting
    /// at `offset`.
    pub(crate) fn holder(&self, offset: TextSize) -> Option<&Command> {
        self.holder_id(offset).map(|id| &self.model.commands[id])
    }

    /// The id of [`Navigation::holder`].
    pub(crate) fn holder_id(&self, offset: TextSize) -> Option<usize> {
        self.model
            .commands
            .iter()
            .enumerate()
            .filter(|(_, c)| c.node.text_range().contains_inclusive(offset))
            .min_by_key(|(_, c)| c.node.text_range().len())
            .map(|(id, _)| id)
    }

    /// The namespace of [`Navigation::holder`]; `""` when plume can't name
    /// it.
    fn holder_namespace(&self, offset: TextSize) -> String {
        self.holder(offset)
            .map(|c| c.namespace.clone())
            .unwrap_or_default()
    }

    /// The word at `offset` that names a variable, the innermost: a `$name`
    /// substitution, a variable name word of a command, an element of a
    /// list of them, or a parameter's name.
    pub(super) fn variable_at(&self, offset: TextSize) -> Option<Occurrence> {
        let mut best: Option<Occurrence> = None;
        let mut offer = |o: Occurrence| {
            if best.as_ref().is_none_or(|b| o.range.len() < b.range.len()) {
                best = Some(o);
            }
        };
        // A class's `variable` declaration first: a tie goes to the first.
        for class in &self.model.classes {
            for (name, range) in &class.variable_words {
                if range.start() <= offset && offset <= range.end() {
                    offer(Occurrence {
                        name: name.clone(),
                        range: *range,
                        scope: 0,
                        namespace: String::new(),
                        class: Some(class.name.clone()),
                    });
                }
            }
        }
        let holder = |at| self.holder(at);
        self.substitutions(Some(offset), &holder, &mut offer);
        self.name_words(Some(offset), &holder, &mut offer);
        for e in &self.model.events {
            if e.kind == VarEventKind::Param
                && e.range.start() <= offset
                && offset <= e.range.end()
                && e.range.len() == TextSize::of(e.name.as_str())
            {
                offer(Occurrence {
                    name: e.name.clone(),
                    range: e.range,
                    scope: e.scope,
                    namespace: String::new(),
                    class: None,
                });
            }
        }
        best
    }

    /// Every word and substitution of the file that names a variable, but
    /// for the parameters of a definition.
    pub(crate) fn variable_words(&self) -> Vec<Occurrence> {
        let holders = self.script_holders();
        let holder = |at| holders.get(&at).map(|&id| &self.model.commands[id]);
        let mut out = Vec::new();
        let mut offer = |o| out.push(o);
        self.substitutions(None, &holder, &mut offer);
        self.name_words(None, &holder, &mut offer);
        out
    }

    /// The command of the model that holds each possible script, by where
    /// the script starts: [`Navigation::holder`] of them all in one pass.
    fn script_holders(&self) -> HashMap<TextSize, usize> {
        let mut starts: Vec<TextSize> = self
            .model
            .possible_scripts
            .iter()
            .map(|s| s.offset)
            .collect();
        starts.sort_unstable();
        let mut out = HashMap::new();
        let mut open: Vec<usize> = Vec::new();
        let mut next = 0;
        for at in starts {
            while let Some(c) = self.model.commands.get(next)
                && c.node.text_range().start() <= at
            {
                open.push(next);
                next += 1;
            }
            while let Some(&id) = open.last()
                && self.model.commands[id].node.text_range().end() < at
            {
                open.pop();
            }
            if let Some(&id) = open.last() {
                out.insert(at, id);
            }
        }
        out
    }

    /// The `$name` substitutions at `offset`, or all of them, in the file's
    /// commands and in the scripts that may be data.
    fn substitutions<'a>(
        &'a self,
        offset: Option<TextSize>,
        holder: &dyn Fn(TextSize) -> Option<&'a Command>,
        offer: &mut dyn FnMut(Occurrence),
    ) {
        let on = |range: TextRange| offset.is_none_or(|o| range.contains_inclusive(o));
        let mut found: Vec<(SyntaxNode, TextSize, &Command)> = Vec::new();
        let nodes = |root: &SyntaxNode, at: Option<TextSize>| -> Vec<SyntaxNode> {
            let Some(at) = at else {
                return root
                    .descendants()
                    .filter(|n| n.kind() == SyntaxKind::VAR_SUBST)
                    .collect();
            };
            if !root.text_range().contains_inclusive(at) {
                return Vec::new();
            }
            root.token_at_offset(at)
                .flat_map(|t| t.parent_ancestors().collect::<Vec<_>>())
                .filter(|n| n.kind() == SyntaxKind::VAR_SUBST)
                .collect()
        };
        if let Some(scope) = self.model.scopes.first() {
            for node in nodes(&scope.body, offset) {
                let command = node
                    .ancestors()
                    .find(|a| a.kind() == SyntaxKind::COMMAND)
                    .and_then(|n| self.model.command_at(&n));
                if let Some(c) = command.and_then(|id| self.model.commands.get(id)) {
                    found.push((node, TextSize::from(0), c));
                }
            }
        }
        for script in &self.model.possible_scripts {
            let local = match offset {
                Some(offset) => match offset.checked_sub(script.offset) {
                    Some(local) => Some(local),
                    None => continue,
                },
                None => None,
            };
            for node in nodes(&script.node, local) {
                if !changes_scope(&node)
                    && let Some(c) = holder(script.offset)
                {
                    found.push((node, script.offset, c));
                }
            }
        }
        for (node, shift, c) in found {
            let range = node.text_range() + shift;
            if c.placement.foreign || !on(range) {
                continue;
            }
            if let Some(name) = subst_name(&node) {
                offer(Occurrence {
                    name,
                    range,
                    scope: c.scope,
                    namespace: c.namespace.clone(),
                    class: None,
                });
            }
        }
    }

    /// The variable name words at `offset`, or all of them: the words a command's binding
    /// gives a `Var` or `VarList` role, in the file's commands and in the
    /// bound commands of the scripts that may be data.
    fn name_words<'a>(
        &'a self,
        offset: Option<TextSize>,
        holder: &dyn Fn(TextSize) -> Option<&'a Command>,
        offer: &mut dyn FnMut(Occurrence),
    ) {
        for c in &self.model.commands {
            if c.placement.foreign
                || c.dialect != Dialect::Tcl
                || offset.is_some_and(|o| !c.node.text_range().contains_inclusive(o))
            {
                continue;
            }
            let words = Words {
                command: c,
                nodes: &c.words,
                shapes: &c.shapes,
                shift: TextSize::from(0),
            };
            if let Some(binding) = &c.binding {
                role_words(&words, &binding.roles, offset, offer);
            }
            my_variable_words(&words, offset, offer);
        }
        for script in &self.model.possible_scripts {
            let local = match offset {
                Some(offset) => match offset.checked_sub(script.offset) {
                    Some(local) if script.node.text_range().contains_inclusive(local) => {
                        Some(local)
                    }
                    _ => continue,
                },
                None => None,
            };
            let Some(holder) = holder(script.offset).filter(|h| !h.placement.foreign) else {
                continue;
            };
            for node in script.node.descendants() {
                if node.kind() != SyntaxKind::COMMAND
                    || local.is_some_and(|l| !node.text_range().contains_inclusive(l))
                    || changes_scope(&node)
                {
                    continue;
                }
                let command_words = command_words(&node);
                let shapes: Vec<WordShape> = command_words.iter().map(word_shape).collect();
                let words = Words {
                    command: holder,
                    nodes: &command_words,
                    shapes: &shapes,
                    shift: script.offset,
                };
                let named = shapes.first().is_some_and(|s| s.value().is_some());
                if named && let Some(binding) = self.registry.bind(Dialect::Tcl, &shapes) {
                    role_words(&words, &binding.roles, local, offer);
                }
                my_variable_words(&words, local, offer);
            }
        }
    }
}

/// The words of a command whose roles are `roles` that name a variable and
/// hold `at` (in the words' own text).
fn role_words(
    w: &Words<'_>,
    roles: &[Role],
    at: Option<TextSize>,
    offer: &mut dyn FnMut(Occurrence),
) {
    let occurrence = |name: String, range: TextRange| Occurrence {
        name,
        range: range + w.shift,
        scope: w.command.scope,
        namespace: w.command.namespace.clone(),
        class: None,
    };
    for (i, word) in w.nodes.iter().enumerate().skip(1) {
        let range = word.text_range();
        if at.is_some_and(|at| !range.contains_inclusive(at)) {
            continue;
        }
        let Some(shape) = w.shapes.get(i) else {
            continue;
        };
        match roles.get(i) {
            Some(Role::Arg(ArgType::Var(_)) | Role::OptionValue(ArgType::Var(_))) => {
                if let Some(name) = word_name(word, shape) {
                    offer(occurrence(name, range));
                }
            }
            Some(Role::Arg(ArgType::VarList(_)) | Role::OptionValue(ArgType::VarList(_))) => {
                let Some(literal) = shape.value() else {
                    continue;
                };
                for (name, _, element) in var_list_names(word, literal) {
                    if at.is_none_or(|at| element.contains_inclusive(at)) {
                        offer(occurrence(name, element));
                    }
                }
            }
            _ => {}
        }
    }
}

/// The words of `my variable a b` that hold `at`.
fn my_variable_words(w: &Words<'_>, at: Option<TextSize>, offer: &mut dyn FnMut(Occurrence)) {
    let literal = |i: usize| value_at(w.shapes, i);
    if literal(0) != Some("my") || literal(1) != Some("variable") {
        return;
    }
    for (i, word) in w.nodes.iter().enumerate().skip(2) {
        let range = word.text_range();
        if at.is_none_or(|at| range.contains_inclusive(at))
            && let Some(name) = literal(i).and_then(base)
        {
            offer(Occurrence {
                name: name.to_owned(),
                range: range + w.shift,
                scope: w.command.scope,
                namespace: w.command.namespace.clone(),
                class: None,
            });
        }
    }
}

/// The commands that run a script in a scope or namespace of their own, or
/// of another frame.
const SCOPE_CHANGERS: [&str; 14] = [
    "proc",
    "method",
    "constructor",
    "destructor",
    "apply",
    "namespace",
    "uplevel",
    "after",
    "interp",
    "oo::define",
    "oo::class",
    "oo::objdefine",
    "oo::object",
    "trace",
];

/// Whether `node`, in a script read from an unknown command's braced word,
/// is inside a command that changes the scope its script runs in (a `proc`
/// body, `uplevel 1 {...}`, `namespace eval`): the holder's scope is then
/// not its own. The innermost command around it doesn't count: it has the
/// substitution as a word, or is the command itself.
pub(crate) fn changes_scope(node: &SyntaxNode) -> bool {
    node.ancestors()
        .filter(|a| a.kind() == SyntaxKind::COMMAND)
        .skip(1)
        .any(|a| names_scope_changer(&a))
}

/// Whether `command` is one of the commands that run a script in a scope or
/// namespace of their own, or of another frame.
pub(crate) fn names_scope_changer(command: &SyntaxNode) -> bool {
    let words = command_words(command);
    let shape = words.first().map(word_shape);
    shape
        .filter(|s| !s.expanded)
        .and_then(|s| s.literal)
        .is_some_and(|name| SCOPE_CHANGERS.contains(&name.strip_prefix("::").unwrap_or(&name)))
}

/// The variable a word names: its literal's base, else the base of a keyed
/// element whose index is substituted.
fn word_name(word: &SyntaxNode, shape: &WordShape) -> Option<String> {
    if shape.expanded {
        return None;
    }
    match shape.value() {
        Some(literal) => base(literal).map(str::to_owned),
        None => keyed_base(word),
    }
}
