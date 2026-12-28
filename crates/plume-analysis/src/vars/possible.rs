//! The words that plume can't see into and may still run as scripts.

#[cfg(doc)]
use super::names::as_data;
use super::names::{
    Named, bare_var_name, is_word, links, name_literal, var_list_names, var_name, writes,
};
use super::{Call, Events};

use plume_signatures::{ArgType, BindStatus, Role, VarAccess};
use plume_syntax::{
    Dialect, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken, TextRange, TextSize, WalkEvent,
    WordShape, command_words, parse, source_text, word_shape,
};

use crate::build::{never_run_text, reconfigures};
use crate::model::{Cause, CommandId, PossibleCommand, PossibleScript, VarEventKind, VarShape};
use crate::names::is_identifier;
use crate::shadow::{Shadowed, is_shadowed, script_dialect};

/// How many braced words deep [`Events::possible_script`] parses.
const POSSIBLE_SCRIPT_DEPTH: usize = 8;

/// A script parsed from a braced word for [`Events::possible_script`].
struct Possible {
    /// A `SCRIPT` of the parsed text.
    node: SyntaxNode,
    /// Where the parsed text starts in the file.
    offset: TextSize,
    dialect: Dialect,
    /// How many braced words deep the parsed text is.
    depth: usize,
}

impl Events<'_> {
    /// A command plume can't see into may set any variable a bare word
    /// names: an unknown command, a call of the file's procs (a
    /// callee can `upvar`), a dynamic command, or a call whose binding isn't
    /// complete.
    pub(super) fn possible_writes(&mut self, id: CommandId) {
        let c = &self.model.commands[id];
        let roles = c.binding.as_ref().map(|b| &b.roles);
        for i in 1..c.words.len() {
            let bound = roles.and_then(|r| r.get(i));
            if matches!(bound, Some(Role::Command | Role::Subcommand)) {
                continue;
            }
            self.unseen_word(id, i);
        }
    }

    /// Word `i` of a command plume can't see into: a bare word naming a
    /// variable is a possible write, and a braced word a possible script.
    pub(super) fn unseen_word(&mut self, id: CommandId, i: usize) {
        let c = &self.model.commands[id];
        let word = &c.words[i];
        // Like data scripts', possible writes have no shape.
        if let Some(name) = bare_var_name(word, &c.shapes[i]) {
            self.push_guess(
                id,
                name,
                VarEventKind::PossibleWrite,
                VarShape::Neutral,
                word.text_range(),
            );
        }
        if !c.shapes[i].expanded
            && let Some(text) = braced_text(word)
        {
            self.possible_script(id, &text);
        }
    }

    /// A braced word of a command plume can't see into may be a script the
    /// command runs here. Its text is parsed as one, and what
    /// its commands may set (writes, links, bare-word arguments of commands
    /// plume can't see into) is a possible write of the command's scope;
    /// their bare-word values are mentions. Its `$name`s already are (see
    /// [`Events::substitutions`]). Nested braced words of commands plume
    /// can't see into are parsed the same way, up to
    /// [`POSSIBLE_SCRIPT_DEPTH`] deep. Nothing in it opens a scope or makes
    /// a definite event, but its commands set the dynamic flags of the
    /// command's scope as the file's own would (see [`Events::abstains`]).
    fn possible_script(&mut self, id: CommandId, text: &SyntaxToken) {
        let mut stack = vec![self.parse_possible(text, TextSize::from(0), 1)];
        while let Some(script) = stack.pop() {
            for command in script
                .node
                .children()
                .filter(|n| n.kind() == SyntaxKind::COMMAND)
            {
                self.possible_command(id, &command, &script, &mut stack);
            }
        }
    }

    /// The events of one command of a possible script, pushing the scripts
    /// nested in it.
    fn possible_command(
        &mut self,
        id: CommandId,
        command: &SyntaxNode,
        script: &Possible,
        stack: &mut Vec<Possible>,
    ) {
        let words = command_words(command);
        let shapes: Vec<WordShape> = words.iter().map(word_shape).collect();
        let name = shapes.first().and_then(WordShape::value);
        let binding = match name {
            Some(n)
                if script.dialect == Dialect::Tcl
                    && !is_shadowed(self.shadow, script.dialect, n) =>
            {
                self.registry.bind(script.dialect, &shapes)
            }
            _ => None,
        };
        let roles = binding.as_ref().map_or(&[][..], |b| b.roles.as_slice());
        for (i, word) in words.iter().enumerate() {
            if roles
                .get(i)
                .is_some_and(|role| never_run_text(word, role).is_some())
            {
                continue;
            }
            for nested in nested_scripts(word) {
                let dialect = if nested.parent().as_ref() == Some(word) {
                    script_dialect(roles.get(i))
                } else {
                    Dialect::Tcl
                };
                stack.push(Possible {
                    node: nested,
                    dialect,
                    ..*script
                });
            }
        }
        if script.dialect != Dialect::Tcl {
            return;
        }
        let command_path = binding.as_ref().map_or_else(Vec::new, |b| {
            self.registry.command_path(script.dialect, &shapes, b)
        });
        let path: Vec<&str> = command_path.iter().map(String::as_str).collect();
        if path == ["namespace", "ensemble", "configure"]
            && let Some(ensemble) = reconfigures(&shapes)
        {
            self.reconfigured.insert(ensemble);
        }
        // It may abstain like the file's own commands, in the scope of the
        // command that holds it.
        if let Some(binding) = &binding {
            let scope = self.model.commands[id].scope;
            let call = Call {
                words: &words,
                shapes: &shapes,
                binding,
            };
            let (writes, reads) = self.abstains(&call, &path, self.model.is_proc_like(scope));
            self.dynamic(scope, writes, reads, Cause::Command(id));
        }
        // As in the file's own scripts, `my` and `next` run methods plume
        // can't see into.
        let seen = binding
            .as_ref()
            .is_some_and(|b| b.status == BindStatus::Complete)
            && !matches!(path.first(), Some(&("my" | "next")));
        for (i, word) in words.iter().enumerate().skip(1) {
            let role = roles.get(i).unwrap_or(&Role::Unbound);
            let guess = !seen;
            let names = if seen {
                possible_names(role, &path, word, &shapes[i])
            } else if matches!(role, Role::Command | Role::Subcommand) {
                continue;
            } else {
                if script.depth < POSSIBLE_SCRIPT_DEPTH
                    && !shapes[i].expanded
                    && let Some(text) = braced_text(word)
                {
                    stack.push(self.parse_possible(&text, script.offset, script.depth + 1));
                }
                bare_var_name(word, &shapes[i])
                    .map(|name| (name, word.text_range(), VarEventKind::PossibleWrite))
                    .into_iter()
                    .collect()
            };
            for (name, range, kind) in names {
                let range = range + script.offset;
                // A link is no write of the name it links, and a value
                // word is only a guess.
                if guess || kind == VarEventKind::Mention || links(&path) {
                    self.push_guess(id, name, kind, VarShape::Neutral, range);
                } else {
                    self.push(id, name, kind, VarShape::Neutral, range);
                }
            }
        }
        self.possible_commands.push(PossibleCommand {
            holder: id,
            range: command.text_range() + script.offset,
            words,
            shapes,
            path: command_path,
        });
    }

    /// The braced text `text` of a possible script whose text starts at
    /// `offset`, parsed as a script at `depth`.
    fn parse_possible(&mut self, text: &SyntaxToken, offset: TextSize, depth: usize) -> Possible {
        let classifier = Shadowed {
            registry: self.registry,
            shadow: self.shadow,
        };
        let possible = Possible {
            node: parse(text.text(), &classifier).syntax_node(),
            offset: offset + text.text_range().start(),
            dialect: Dialect::Tcl,
            depth,
        };
        self.possible_scripts.push(PossibleScript {
            node: possible.node.clone(),
            offset: possible.offset,
        });
        possible
    }
}

/// The possible writes and mentions of a word of a command in a possible
/// script whose binding is complete, by its role: what the event in the
/// file's own scripts would be, as [`as_data`] makes it.
fn possible_names(
    role: &Role,
    path: &[&str],
    word: &SyntaxNode,
    shape: &WordShape,
) -> Vec<(String, TextRange, VarEventKind)> {
    match role {
        Role::Arg(ArgType::Var(r)) | Role::OptionValue(ArgType::Var(r)) => {
            let Named::Local(name, _) = var_name(path, word, shape) else {
                return Vec::new();
            };
            let kind = if writes(*r) {
                VarEventKind::PossibleWrite
            } else {
                VarEventKind::Mention
            };
            vec![(name, word.text_range(), kind)]
        }
        Role::Arg(ArgType::VarList(r)) | Role::OptionValue(ArgType::VarList(r))
            if r.access != VarAccess::Read =>
        {
            let Some(literal) = &shape.literal else {
                return Vec::new();
            };
            var_list_names(word, literal)
                .into_iter()
                .map(|(name, _, range)| (name, range, VarEventKind::PossibleWrite))
                .collect()
        }
        role if role.is_data() => name_literal(word, shape)
            .filter(|l| is_identifier(l))
            .map(|name| vec![(name.to_owned(), word.text_range(), VarEventKind::Mention)])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The text of a braced word the parser left unparsed.
fn braced_text(word: &SyntaxNode) -> Option<SyntaxToken> {
    if word.kind() != SyntaxKind::BRACED_WORD {
        return None;
    }
    word.children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::BRACED_TEXT)
}

/// The outermost `SCRIPT`s in a word.
fn nested_scripts(word: &SyntaxNode) -> Vec<SyntaxNode> {
    let mut out = Vec::new();
    let mut walk = word.preorder();
    while let Some(event) = walk.next() {
        if let WalkEvent::Enter(node) = event
            && node.kind() == SyntaxKind::SCRIPT
        {
            walk.skip_subtree();
            out.push(node);
        }
    }
    out
}

/// Whether plume reads a script word: a braced script, or a bare command
/// name (one command without arguments, like `break`).
pub(super) fn readable_script(word: &SyntaxNode) -> bool {
    word.children().any(|n| n.kind() == SyntaxKind::SCRIPT)
        || (word.kind() == SyntaxKind::BARE_WORD && is_identifier(&source_text(word)))
}

/// Whether plume reads every arm body of a `switch` arm list: each is a
/// readable script or `-`.
pub(super) fn readable_arms(word: &SyntaxNode) -> bool {
    let Some(arms) = word.children().find(|n| n.kind() == SyntaxKind::ARM_LIST) else {
        return false;
    };
    let elements: Vec<SyntaxNode> = arms.children().filter(|n| is_word(n.kind())).collect();
    elements
        .iter()
        .skip(1)
        .step_by(2)
        .all(|body| readable_script(body) || body.text() == "-")
}
