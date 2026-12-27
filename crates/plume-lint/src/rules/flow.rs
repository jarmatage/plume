//! The order the commands of a body run in, as far as the variable rules
//! need it.

use plume_analysis::{CommandId, FileModel, VarEvent, VarEventKind};
use plume_signatures::{ArgType, Role};
use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, TextSize, split_list};

/// The order commands run in, as far as it decides whether a definer runs
/// before a read.
pub(super) struct Flow<'a> {
    pub(super) model: &'a FileModel,
}

impl Flow<'_> {
    /// Whether definer `d` sets its variable before read `r` on every path
    /// to it (or on every path plume can't tell apart from one):
    /// - a parameter;
    /// - a loop variable read in the loop's body, or a `switch` match
    ///   variable read in one of its bodies;
    /// - a definite definer (a link, or a loop variable `foreach` always
    ///   sets, see [`Flow::list_assignment`]) that
    ///   [runs before](Flow::runs_before) the read;
    /// - a `regexp` match variable read where the match must have
    ///   succeeded ([`Flow::guards`]).
    pub(super) fn dominates(&self, d: &VarEvent, r: &VarEvent) -> bool {
        match d.kind {
            VarEventKind::Param => true,
            _ if self.loop_variable(d, r) || self.switch_variable(d, r) => true,
            _ if d.definite || d.kind == VarEventKind::Link || self.list_assignment(d) => {
                self.runs_before(d, r)
            }
            VarEventKind::Write { .. } => self.guards(d, r),
            _ => false,
        }
    }

    /// Whether read `r` is in a script whose errors are caught: a `catch`'s,
    /// or the body of a `try` with an `on error` or `trap` handler.
    pub(super) fn caught(&self, r: &VarEvent) -> bool {
        self.model
            .commands
            .get(r.command)
            .is_some_and(|rc| self.caught_in(&rc.chain, r.range.start()))
    }

    /// Whether the errors of command `id` are caught as those of a read are,
    /// also by a command outside the script that a `namespace eval`,
    /// `uplevel` or the like around `id` runs.
    pub(super) fn caught_command(&self, id: CommandId) -> bool {
        self.model
            .commands
            .get(id)
            .is_some_and(|c| self.caught_in(&c.run_chain, c.node.text_range().start()))
    }

    /// Whether a command of `chain`, the last one aside, catches the errors
    /// of what is at `offset`.
    fn caught_in(&self, chain: &[CommandId], offset: TextSize) -> bool {
        chain[..chain.len().saturating_sub(1)].iter().any(|&c| {
            let Some(i) = self.word_at(c, offset) else {
                return false;
            };
            if !matches!(self.role(c, i), Some(Role::Arg(ArgType::Script(_)))) {
                return false;
            }
            let shapes = &self.model.commands[c].shapes;
            let literal = |k: usize| shapes.get(k).and_then(|s| s.literal.as_deref());
            match self.path(c) {
                [p] if p == "catch" => true,
                [p] if p == "try" => {
                    i == 1
                        && (2..shapes.len()).any(|k| {
                            literal(k) == Some("trap")
                                || (literal(k) == Some("on")
                                    && matches!(literal(k + 1), Some("error" | "1")))
                        })
                }
                _ => false,
            }
        })
    }

    /// Whether `offset` is in a script that command `id` runs.
    pub(super) fn runs_script_at(&self, id: CommandId, offset: TextSize) -> bool {
        let role = self.word_at(id, offset).and_then(|i| self.role(id, i));
        matches!(
            role,
            Some(
                Role::Arg(ArgType::Script(_) | ArgType::SwitchArms)
                    | Role::OptionValue(ArgType::Script(_))
            )
        )
    }

    /// The command path of command `id`.
    fn path(&self, id: CommandId) -> &[String] {
        &self.model.commands[id].path
    }

    /// The role of word `i` of command `id`.
    fn role(&self, id: CommandId, i: usize) -> Option<&Role> {
        let c = &self.model.commands[id];
        c.binding.as_ref().and_then(|b| b.roles.get(i))
    }

    /// The word of command `id` that holds `offset`.
    fn word_at(&self, id: CommandId, offset: TextSize) -> Option<usize> {
        self.model.commands[id]
            .words
            .iter()
            .position(|w| w.text_range().contains(offset))
    }

    /// Whether `d` is a write of a `VarList` word (`foreach`, `lmap`, `dict
    /// for`, `try`'s handlers) and `r` is in a script word of the same
    /// command after it.
    fn loop_variable(&self, d: &VarEvent, r: &VarEvent) -> bool {
        let (Some(list), Some(body)) = (
            self.word_at(d.command, d.range.start()),
            self.word_at(d.command, r.range.start()),
        ) else {
            return false;
        };
        is_var_list(self.role(d.command, list))
            && body > list
            && matches!(
                self.role(d.command, body),
                Some(Role::Arg(ArgType::Script(_)) | Role::OptionValue(ArgType::Script(_)))
            )
            && r.command != d.command
    }

    /// Whether `d` is a `switch`'s `-matchvar` or `-indexvar` and `r` is in
    /// one of its bodies: `switch` sets them before it runs the body of the
    /// arm that matched (to an empty list for `default`, tclsh 8.6).
    fn switch_variable(&self, d: &VarEvent, r: &VarEvent) -> bool {
        let (Some(var), Some(body)) = (
            self.word_at(d.command, d.range.start()),
            self.word_at(d.command, r.range.start()),
        ) else {
            return false;
        };
        self.path(d.command) == ["switch"]
            && matches!(
                self.role(d.command, var),
                Some(Role::OptionValue(ArgType::Var(_)))
            )
            && body > var
            && matches!(
                self.role(d.command, body),
                Some(Role::Arg(ArgType::SwitchArms | ArgType::Script(_)))
            )
            && r.command != d.command
    }

    /// Whether `d` is a loop variable of a `foreach` that sets it: `foreach
    /// {a b} $l break` (the old idiom for `lassign`), or a loop over
    /// literal lists that aren't empty.
    fn list_assignment(&self, d: &VarEvent) -> bool {
        let c = &self.model.commands[d.command];
        if self.path(d.command) != ["foreach"]
            || !self
                .word_at(d.command, d.range.start())
                .is_some_and(|i| is_var_list(self.role(d.command, i)))
        {
            return false;
        }
        let body = c.words.last().map(|w| w.text().to_string());
        if matches!(body.as_deref(), Some("break" | "{break}")) {
            return true;
        }
        // The list words follow the variable lists, up to the body.
        let lists = (2..c.words.len().saturating_sub(1)).step_by(2);
        lists.clone().count() > 0
            && lists.into_iter().all(|i| {
                c.shapes[i]
                    .value()
                    .and_then(split_list)
                    .is_some_and(|items| !items.is_empty())
            })
    }

    /// Whether `d`'s command runs before `r` whenever `r` runs: its command
    /// is in a script that `r`'s command is in or nested in, before it, or
    /// in a command substitution that runs before `r` (`if {[catch {...}
    /// msg]} {return $msg}`), or in the start script of a `for` that `r` is
    /// in.
    pub(super) fn runs_before(&self, d: &VarEvent, r: &VarEvent) -> bool {
        let model = self.model;
        let (Some(dc), Some(rc)) = (model.commands.get(d.command), model.commands.get(r.command))
        else {
            return false;
        };
        let depth = shared(&dc.chain, &rc.chain);
        // `d`'s command holds the read, or is its command.
        if depth >= dc.chain.len() {
            return false;
        }
        if !dc.chain[depth..]
            .windows(2)
            .all(|w| self.substituted(w[0], w[1], false))
        {
            return false;
        }
        let inner = dc.chain[depth];
        let pos = match rc.chain.get(depth) {
            Some(&next) if same_parent(&model.commands[inner].node, &model.commands[next].node) => {
                return inner < next;
            }
            Some(&next) => model.commands[next].node.text_range().start(),
            None => r.range.start(),
        };
        let Some(&outer) = depth.checked_sub(1).and_then(|i| dc.chain.get(i)) else {
            return false;
        };
        self.earlier_in(outer, inner, pos)
    }

    /// Whether command `a`, nested in a word of command `c`, runs before
    /// what is at `pos` in `c` whenever that runs. An `if` gets to the
    /// bodies after a condition only through it.
    fn earlier_in(&self, c: CommandId, a: CommandId, pos: TextSize) -> bool {
        let model = self.model;
        let node = &model.commands[a].node;
        let (Some(i), Some(j)) = (
            self.word_at(c, node.text_range().start()),
            self.word_at(c, pos),
        ) else {
            return false;
        };
        let before = j > i || (j == i && node.text_range().end() <= pos);
        if self.substituted(c, a, true) {
            // Words are substituted before the command runs its braced
            // scripts and expressions; an expression runs from left to
            // right.
            let in_expr = self.in_expr(c, a);
            let braced = model.commands[c].words[j].kind() == SyntaxKind::BRACED_WORD;
            return before || (!in_expr && braced);
        }
        // `for`'s start script runs before its other words.
        self.path(c) == ["for"]
            && i == 1
            && j != i
            && node.parent().and_then(|s| s.parent()).as_ref() == Some(&model.commands[c].words[i])
    }

    /// Whether `d` is a write of a `regexp` whose success the read needs to
    /// run: the match is a command substitution that is the whole
    /// condition of an `if`, `elseif` or `while`, or an operand of its
    /// top-level `&&` chain, and the read is in the body that condition
    /// guards or in a later operand of the chain. Anywhere else the match
    /// may have failed: past `||` or `?`, in an `else` or later branch,
    /// under `!` or a comparison. The one exception is the plain `else`
    /// body of an `if` whose condition is exactly `![regexp ...]`. A `scan`
    /// or `binary scan` never guards: one that stops part way sets only
    /// some of its variables, and its count is true anyway.
    fn guards(&self, d: &VarEvent, r: &VarEvent) -> bool {
        let model = self.model;
        let (Some(dc), Some(rc)) = (model.commands.get(d.command), model.commands.get(r.command))
        else {
            return false;
        };
        let depth = shared(&dc.chain, &rc.chain);
        // The match is right in the shared command's condition.
        if depth == 0 || dc.chain.len() != depth + 1 {
            return false;
        }
        let (outer, inner) = (dc.chain[depth - 1], dc.chain[depth]);
        if self.path(inner) != ["regexp"]
            || !matches!(self.path(outer), [p] if p == "if" || p == "while")
        {
            return false;
        }
        let Some(subst) = sole_substitution(&model.commands[inner].node) else {
            return false;
        };
        let Some(i) = self.word_at(outer, subst.text_range().start()) else {
            return false;
        };
        let condition = &model.commands[outer].words[i];
        let Some(expr) = condition.children().find(|n| n.kind() == SyntaxKind::EXPR) else {
            return false;
        };
        if self.role(outer, i) != Some(&Role::Arg(ArgType::Expr)) {
            return false;
        }
        let pos = match rc.chain.get(depth) {
            Some(&next) => model.commands[next].node.text_range().start(),
            None => r.range.start(),
        };
        let Some(j) = self.word_at(outer, pos) else {
            return false;
        };
        // The first body after word `from` (past an `if`'s `then` or
        // `else`).
        let words = model.commands[outer].words.len();
        let next_body = |from: usize| {
            (from + 1..words)
                .find(|&w| matches!(self.role(outer, w), Some(Role::Arg(ArgType::Script(_)))))
        };
        if and_operands(&expr).is_some_and(|operands| operands.contains(&subst)) {
            // A later operand of the chain, or the body it guards.
            return if j == i {
                pos >= subst.text_range().end()
            } else {
                next_body(i) == Some(j)
            };
        }
        // `if {![regexp ...]} {...} else {...}`: the `else` body runs only
        // when the match succeeded. Not an `elseif`'s bodies.
        let else_body = next_body(i).and_then(|then| {
            let other = next_body(then)?;
            (then + 1..other)
                .all(|w| self.role(outer, w) != Some(&Role::Arg(ArgType::Expr)))
                .then_some(other)
        });
        self.path(outer) == ["if"] && negated_operand(&expr) == Some(subst) && else_body == Some(j)
    }

    /// Whether command `inner` is the script of a command substitution in a
    /// word of command `outer` that is substituted whenever `outer` runs (or,
    /// with `any_if`, whenever `outer` gets to that word): in a bare or
    /// quoted word, or in an expression `outer` always evaluates (not a
    /// later `if` condition, unless `any_if`) with no `||`, `?` or `&&`
    /// before it.
    fn substituted(&self, outer: CommandId, inner: CommandId, any_if: bool) -> bool {
        let model = self.model;
        let (o, n) = (&model.commands[outer], &model.commands[inner]);
        let Some(subst) = n
            .node
            .parent()
            .and_then(|s| s.parent())
            .filter(|p| p.kind() == SyntaxKind::CMD_SUBST)
        else {
            return false;
        };
        if subst
            .ancestors()
            .find(|a| a.kind() == SyntaxKind::COMMAND)
            .as_ref()
            != Some(&o.node)
        {
            return false;
        }
        let Some(i) = self.word_at(outer, subst.text_range().start()) else {
            return false;
        };
        let word = &o.words[i];
        if !self.in_expr(outer, inner) {
            return matches!(word.kind(), SyntaxKind::BARE_WORD | SyntaxKind::QUOTED_WORD);
        }
        let expr = matches!(
            self.role(outer, i),
            Some(Role::Arg(ArgType::Expr) | Role::OptionValue(ArgType::Expr))
        );
        let first_condition = any_if
            || self.path(outer) != ["if"]
            || o.binding.as_ref().is_some_and(|b| {
                b.roles.iter().position(|r| *r == Role::Arg(ArgType::Expr)) == Some(i)
            });
        let offset = usize::from(subst.text_range().start() - word.text_range().start());
        let text = word.text().to_string();
        let lead = text.get(..offset).unwrap_or(&text);
        let skips = lead.contains("||") || lead.contains('?') || lead.contains("&&");
        expr && first_condition && !skips
    }

    /// Whether command `inner`'s command substitution in `outer` is inside
    /// an expression.
    fn in_expr(&self, outer: CommandId, inner: CommandId) -> bool {
        let o = &self.model.commands[outer].node;
        self.model.commands[inner]
            .node
            .ancestors()
            .take_while(|a| a != o)
            .any(|a| a.kind() == SyntaxKind::EXPR)
    }
}

/// How many commands two chains share from their start.
fn shared(a: &[CommandId], b: &[CommandId]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Whether two commands are in the same script.
fn same_parent(a: &SyntaxNode, b: &SyntaxNode) -> bool {
    a.parent().is_some() && a.parent() == b.parent()
}

fn is_var_list(role: Option<&Role>) -> bool {
    matches!(
        role,
        Some(Role::Arg(ArgType::VarList(_)) | Role::OptionValue(ArgType::VarList(_)))
    )
}

/// The command substitution whose script is `command` and nothing else.
fn sole_substitution(command: &SyntaxNode) -> Option<SyntaxNode> {
    let script = command.parent()?;
    let subst = script
        .parent()
        .filter(|p| p.kind() == SyntaxKind::CMD_SUBST)?;
    let mut commands = script
        .children()
        .filter(|n| n.kind() == SyntaxKind::COMMAND);
    (commands.next().as_ref() == Some(command) && commands.next().is_none()).then_some(subst)
}

/// The operands of the top-level `&&` chain of expression `expr` (one
/// operand when it has no `&&`), through parentheses: each is true
/// whenever the whole is. `None` for an expression plume didn't parse into
/// one tree.
fn and_operands(expr: &SyntaxNode) -> Option<Vec<SyntaxNode>> {
    fn add(node: SyntaxNode, out: &mut Vec<SyntaxNode>) -> Option<()> {
        let is_and = node.kind() == SyntaxKind::BINARY_EXPR
            && node
                .children_with_tokens()
                .filter_map(SyntaxElement::into_token)
                .any(|t| t.kind() == SyntaxKind::OP && t.text() == "&&");
        if is_and || node.kind() == SyntaxKind::PAREN_EXPR {
            let mut parts = node.children().peekable();
            parts.peek()?;
            for part in parts {
                add(part, out)?;
            }
        } else {
            out.push(node);
        }
        Some(())
    }
    let mut children = expr.children();
    let (Some(top), None) = (children.next(), children.next()) else {
        return None;
    };
    let mut out = Vec::new();
    add(top, &mut out)?;
    Some(out)
}

/// The operand of an expression that is exactly one `!` and that operand.
fn negated_operand(expr: &SyntaxNode) -> Option<SyntaxNode> {
    let mut children = expr.children();
    let (Some(top), None) = (children.next(), children.next()) else {
        return None;
    };
    let not = top.kind() == SyntaxKind::UNARY_EXPR
        && top
            .children_with_tokens()
            .filter_map(SyntaxElement::into_token)
            .any(|t| t.kind() == SyntaxKind::OP && t.text() == "!");
    let mut operands = top.children();
    match (not, operands.next(), operands.next()) {
        (true, Some(operand), None) => Some(operand),
        _ => None,
    }
}
