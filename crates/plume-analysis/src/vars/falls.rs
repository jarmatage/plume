//! Which variables the branches of a command write, and whether control passes them.

use super::Events;
use super::names::is_word;

use plume_signatures::{ArgType, BindStatus, Binding, Role, ScriptContext, literal_bool};
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, TextRange, source_text, word_shape};

use crate::model::{Command, CommandId, ScopeId, Target, VarEventKind, VarShape};

impl Events<'_> {
    /// A command every run of which that falls through to the next command
    /// definitely writes a variable writes it definitely too: one more
    /// `Write` of it at the end of the command, an assignment when all the
    /// writes it stands for are (a `PossibleWrite` when some of the paths
    /// only may write it). Such a command is an `if` with an `else`,
    /// or a `switch` with a `default` arm, each of whose bodies writes it at
    /// its top level or leaves (`return`, `error`, `break`, ...); a `try`
    /// whose handlers all leave, for its body's writes, and for its
    /// `finally` script's; and an `if` whose first condition is a `catch`
    /// and whose first body leaves, for the caught script's. An `if` whose
    /// first condition is a failed match (`![regexp ...]`) has the match's
    /// writes on the paths past that condition. Innermost first, so a nested
    /// one counts for the scripts around it.
    pub(super) fn branch_writes(&mut self) {
        let model = self.model;
        let mut by_command: Vec<Vec<usize>> = vec![Vec::new(); model.commands.len()];
        for (k, e) in self.found.iter().enumerate() {
            if let Some(v) = by_command.get_mut(e.command) {
                v.push(k);
            }
        }
        for id in (0..model.commands.len()).rev() {
            let c = &model.commands[id];
            let Some(falls) = self.falls_through(id) else {
                continue;
            };
            let writes = |body: &SyntaxNode| self.top_writes(body, c.scope, &by_command);
            // What a path through a body writes; `None` when it leaves, so
            // no path falls through it.
            let through = |body: &Body| match body {
                Body::Script(script) if !self.leaves(body) => Some(writes(script)),
                _ => None,
            };
            let meet = |a: Option<Writes>, b: Option<Writes>| match (a, b) {
                (None, x) | (x, None) => x,
                (Some(a), Some(b)) => Some(intersect(a, &b)),
            };
            // What every path through one of `bodies` writes; with no
            // `else` or `default`, a path through none writes nothing.
            let every = |bodies: &[Body]| {
                if falls.exhaustive {
                    bodies.iter().map(through).fold(None, meet)
                } else {
                    Some(Writes::new())
                }
            };
            let after = match (falls.matched, falls.bodies.split_first()) {
                // The other branches run after the match succeeded.
                (Some(matched), Some((first, rest))) => {
                    let mut set = Writes::new();
                    for &k in &by_command[matched] {
                        if let VarEventKind::Write { assignment } = self.found[k].kind {
                            let name = self.found[k].name.clone();
                            set = union(set, vec![Written::definite(name, assignment)]);
                        }
                    }
                    meet(through(first), every(rest).map(|x| union(set, x)))
                }
                _ => every(&falls.bodies),
            };
            let mut names = after.unwrap_or_default();
            for body in &falls.always {
                names = union(names, writes(body));
            }
            let end = TextRange::empty(c.node.text_range().end());
            for w in names {
                let kind = if w.definite {
                    VarEventKind::Write {
                        assignment: w.assignment,
                    }
                } else {
                    VarEventKind::PossibleWrite
                };
                by_command[id].push(self.found.len());
                self.push(id, w.name, kind, VarShape::Neutral, end);
            }
        }
    }

    /// The definite and possible writes at the top level of a script of
    /// scope `scope` (the events of its own commands, not of nested ones).
    fn top_writes(&self, body: &SyntaxNode, scope: ScopeId, by_command: &[Vec<usize>]) -> Writes {
        let mut names = Writes::new();
        let commands = body
            .children()
            .filter(|n| n.kind() == SyntaxKind::COMMAND)
            .filter_map(|n| self.model.command_at(&n));
        for k in commands.flat_map(|cmd| by_command[cmd].iter().copied()) {
            let e = &self.found[k];
            let written = match e.kind {
                VarEventKind::Write { assignment } if e.definite => {
                    Written::definite(e.name.clone(), assignment)
                }
                VarEventKind::PossibleWrite => Written {
                    name: e.name.clone(),
                    assignment: false,
                    definite: false,
                },
                _ => continue,
            };
            if e.scope == scope {
                names = union(names, vec![written]);
            }
        }
        names
    }

    /// Whether a body never falls through: one of its top-level commands
    /// leaves the script (`return`, `error`, `throw`, `break`, `continue`,
    /// `exit`, `tailcall`).
    fn leaves(&self, body: &Body) -> bool {
        let script = match body {
            Body::Leaves => return true,
            Body::Script(script) => script,
        };
        script
            .children()
            .filter(|n| n.kind() == SyntaxKind::COMMAND)
            .filter_map(|n| self.model.command_at(&n))
            .any(|id| {
                self.model.commands[id].target == Target::Signature
                    && matches!(
                        self.model.commands[id].path.as_slice(),
                        [p] if matches!(
                            p.as_str(),
                            "return" | "error" | "throw" | "break" | "continue" | "exit" | "tailcall"
                        )
                    )
            })
    }

    /// The bodies of command `id` that decide what it writes on every run
    /// that falls through it (see [`Events::branch_writes`]); `None` when it
    /// has none or plume can't read one of them.
    fn falls_through(&self, id: CommandId) -> Option<Falls> {
        let c = &self.model.commands[id];
        let binding = c.binding.as_ref()?;
        if c.dialect != Dialect::Tcl
            || c.target != Target::Signature
            || binding.status != BindStatus::Complete
        {
            return None;
        }
        let words: Vec<(&SyntaxNode, &Role)> = c.words.iter().zip(&binding.roles).collect();
        match self.model.commands[id].path.as_slice() {
            [p] if p == "if" => self.if_falls(c, binding, &words),
            [p] if p == "switch" => switch_falls(c, binding, &words),
            [p] if p == "try" => self.try_falls(&words),
            _ => None,
        }
    }

    /// [`Events::falls_through`] for an `if`.
    fn if_falls(
        &self,
        c: &Command,
        binding: &Binding,
        words: &[(&SyntaxNode, &Role)],
    ) -> Option<Falls> {
        let conditions: Vec<&SyntaxNode> = words
            .iter()
            .filter(|(_, r)| **r == Role::Arg(ArgType::Expr))
            .map(|(w, _)| *w)
            .collect();
        // An `else`, even one that never runs, leaves no way past
        // the arms.
        let count = |wanted: [ArgType; 2]| {
            words
                .iter()
                .filter(|(_, r)| matches!(r, Role::Arg(ty) if wanted.contains(ty)))
                .count()
        };
        let has_else = count([ArgType::Script(ScriptContext::Same), ArgType::DeadScript])
            > count([ArgType::Expr, ArgType::DeadExpr]);
        let bodies: Vec<Body> = words
            .iter()
            .filter(|(_, r)| matches!(r, Role::Arg(ArgType::Script(_))))
            .map(|(w, _)| body_of(w))
            .collect::<Option<_>>()?;
        let mut falls = Falls::default();
        if let Some(condition) = conditions.first() {
            // A `catch` whose failure leaves: what falls through
            // ran the caught script to its end.
            if bodies.first().is_some_and(|first| self.leaves(first))
                && let Some(caught) = self.sole_catch(condition)
            {
                falls.always.push(caught);
            }
            falls.matched = self.failed_match(condition);
        }
        // So does a condition that is always true.
        falls.exhaustive = has_else
            || c.shapes.iter().zip(&binding.roles).any(|(shape, role)| {
                *role == Role::Arg(ArgType::Expr)
                    && literal_bool(shape.literal.as_deref()) == Some(true)
            });
        falls.bodies = bodies;
        Some(falls)
    }

    /// [`Events::falls_through`] for a `try`.
    fn try_falls(&self, words: &[(&SyntaxNode, &Role)]) -> Option<Falls> {
        let mut falls = Falls::default();
        let mut handlers_leave = true;
        let mut body = None;
        // A `-` handler's body is the next one's, a `Value`.
        for (i, (word, role)) in words.iter().enumerate() {
            if !matches!(role, Role::Arg(ArgType::Script(_))) {
                continue;
            }
            let script = body_of(word)?;
            let after = |r: &Role| i > 0 && words[i - 1].1 == r;
            if body.is_none() {
                body = Some(script);
            } else if after(&Role::Keyword) {
                // `finally`'s script always runs.
                let Body::Script(script) = script else {
                    return None;
                };
                falls.always.push(script);
            } else {
                handlers_leave &= self.leaves(&script);
            }
        }
        if let Some(Body::Script(body)) = body
            && handlers_leave
        {
            falls.always.insert(0, body);
        }
        Some(falls)
    }

    /// The command of a condition that is one command substitution and
    /// nothing else, `{[cmd ...]}`, or `{![cmd ...]}` when `negated`.
    fn sole_command(&self, condition: &SyntaxNode, negated: bool) -> Option<CommandId> {
        let expr = condition
            .children()
            .find(|n| n.kind() == SyntaxKind::EXPR)?;
        let subst = expr
            .descendants()
            .find(|n| n.kind() == SyntaxKind::CMD_SUBST)?;
        let text = source_text(condition);
        let inner = text.strip_prefix('{')?.strip_suffix('}')?.trim();
        let inner = if negated {
            inner.strip_prefix('!')?.trim_start()
        } else {
            inner
        };
        if subst.text() != inner {
            return None;
        }
        let script = subst.children().find(|n| n.kind() == SyntaxKind::SCRIPT)?;
        let mut commands = script
            .children()
            .filter(|n| n.kind() == SyntaxKind::COMMAND);
        let (Some(command), None) = (commands.next(), commands.next()) else {
            return None;
        };
        let id = self.model.command_at(&command)?;
        (self.model.commands[id].target == Target::Signature).then_some(id)
    }

    /// The script caught by a condition that is one `[catch {script} ...]`.
    fn sole_catch(&self, condition: &SyntaxNode) -> Option<SyntaxNode> {
        let id = self.sole_command(condition, false)?;
        let c = &self.model.commands[id];
        let binding = c.binding.as_ref()?;
        if self.model.commands[id].path != ["catch"] {
            return None;
        }
        let i = binding
            .roles
            .iter()
            .position(|r| matches!(r, Role::Arg(ArgType::Script(_))))?;
        match body_of(&c.words[i])? {
            Body::Script(script) => Some(script),
            Body::Leaves => None,
        }
    }

    /// The command of a condition that is one failed match,
    /// `{![regexp ...]}`. Only `regexp` sets all its variables when it
    /// matches: a `scan` or `binary scan` that stops part way sets only
    /// some, and its count is true anyway.
    fn failed_match(&self, condition: &SyntaxNode) -> Option<CommandId> {
        let id = self.sole_command(condition, true)?;
        (self.model.commands[id].path == ["regexp"]).then_some(id)
    }

    /// Whether a command's result is used: it is the last command of a
    /// command substitution, or of an `lmap` or `dict map` body (it makes
    /// the mapped value).
    pub(super) fn result_used(&self, command: &SyntaxNode) -> bool {
        let Some(script) = command.parent() else {
            return false;
        };
        // The first later command settles it, so a long script costs no
        // more than its own length over all its commands.
        let later = std::iter::successors(command.next_sibling(), SyntaxNode::next_sibling)
            .any(|n| n.kind() == SyntaxKind::COMMAND);
        if later {
            return false;
        }
        let Some(holder) = script.parent() else {
            return false;
        };
        if holder.kind() == SyntaxKind::CMD_SUBST {
            return true;
        }
        // The body is the last word of the map command.
        let Some(id) = holder.parent().and_then(|n| self.model.command_at(&n)) else {
            return false;
        };
        let c = &self.model.commands[id];
        let path: Vec<&str> = self.model.commands[id]
            .path
            .iter()
            .map(String::as_str)
            .collect();
        c.target == Target::Signature
            && c.words.last() == Some(&holder)
            && matches!(path.as_slice(), ["lmap"] | ["dict", "map"])
    }
}

/// A variable some writes set, as [`Events::branch_writes`] adds them up.
struct Written {
    name: String,
    /// All of the writes assign.
    assignment: bool,
    /// Some of them definitely set it; otherwise they only may.
    definite: bool,
}

impl Written {
    fn definite(name: String, assignment: bool) -> Written {
        Written {
            name,
            assignment,
            definite: true,
        }
    }
}

type Writes = Vec<Written>;

/// The variables both `a` and `b` set: definitely when both do.
fn intersect(a: Writes, b: &Writes) -> Writes {
    a.into_iter()
        .filter_map(|w| {
            let here = b.iter().find(|x| x.name == w.name)?;
            Some(Written {
                assignment: w.assignment && here.assignment,
                definite: w.definite && here.definite,
                ..w
            })
        })
        .collect()
}

/// The variables `a` or `b` sets: definitely when either does.
fn union(mut a: Writes, b: Writes) -> Writes {
    for w in b {
        match a.iter_mut().find(|x| x.name == w.name) {
            Some(before) => {
                before.assignment &= w.assignment;
                before.definite |= w.definite;
            }
            None => a.push(w),
        }
    }
    a
}

/// [`Events::falls_through`] for a `switch`.
fn switch_falls(c: &Command, binding: &Binding, words: &[(&SyntaxNode, &Role)]) -> Option<Falls> {
    // The pattern and body words after the string.
    let arms: Vec<SyntaxNode> = if let Some((word, _)) = words
        .iter()
        .find(|(_, r)| **r == Role::Arg(ArgType::SwitchArms))
    {
        word.children()
            .find(|n| n.kind() == SyntaxKind::ARM_LIST)?
            .children()
            .filter(|n| is_word(n.kind()))
            .collect()
    } else {
        let first = binding
            .roles
            .iter()
            .position(|r| *r == Role::Arg(ArgType::Value))?;
        c.words[first + 1..].to_vec()
    };
    if arms.len() < 2 || arms.len() % 2 == 1 {
        return None;
    }
    let last = &arms[arms.len() - 2];
    if word_shape(last).literal.as_deref() != Some("default") {
        return None;
    }
    let bodies = arms
        .iter()
        .skip(1)
        .step_by(2)
        .filter(|body| body.text() != "-")
        .map(body_of)
        .collect::<Option<_>>()?;
    Some(Falls {
        bodies,
        exhaustive: true,
        ..Falls::default()
    })
}

/// The bodies that decide what a command writes on every run that falls
/// through it.
#[derive(Default)]
struct Falls {
    /// The branches' bodies: what falls through one wrote what it writes,
    /// unless it leaves.
    bodies: Vec<Body>,
    /// One of `bodies` always runs (an `if` with an `else`, a `switch` with
    /// a `default` arm).
    exhaustive: bool,
    /// The first condition is this failed match (`![regexp ...]`): what
    /// falls through the other branches, or past them all, matched.
    matched: Option<CommandId>,
    /// These ran to their end.
    always: Vec<SyntaxNode>,
}

/// A body word of an `if`, `switch` or `try`.
enum Body {
    Script(SyntaxNode),
    /// A bare `break`, `continue` or `return`.
    Leaves,
}

/// The body a word holds: a braced script, or a bare word that leaves.
fn body_of(word: &SyntaxNode) -> Option<Body> {
    if let Some(script) = word.children().find(|n| n.kind() == SyntaxKind::SCRIPT) {
        return Some(Body::Script(script));
    }
    (word.kind() == SyntaxKind::BARE_WORD
        && matches!(source_text(word).as_str(), "break" | "continue" | "return"))
    .then_some(Body::Leaves)
}
