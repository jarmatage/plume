//! What a scope may hold, and whether a read may fail.

use plume_analysis::{CommandId, VarEvent};
use plume_signatures::{ArgType, Role};
use plume_syntax::TextSize;

use super::Ctx;
use crate::rules::flow::Flow;

impl Ctx<'_> {
    /// Whether `read` is in a script whose errors are caught: a `catch`'s,
    /// or the body of a `try` with an `on error` or `trap` handler.
    pub(crate) fn caught(&self, read: &VarEvent) -> bool {
        self.model
            .commands
            .get(read.command)
            .and_then(|rc| self.catcher_in(&rc.chain, read.range.start()))
            .is_some()
    }

    /// The command that catches the errors of command `id` as those of a read
    /// are, also one outside the script that a `namespace eval`,
    /// `uplevel` or the like around `id` runs.
    pub(super) fn catcher(&self, id: CommandId) -> Option<CommandId> {
        let command = self.model.commands.get(id)?;
        self.catcher_in(&command.run_chain, command.node.text_range().start())
    }

    /// Whether the errors of command `id` are caught ([`Ctx::catcher`]).
    pub(crate) fn caught_command(&self, id: CommandId) -> bool {
        self.catcher(id).is_some()
    }

    /// The command of `chain`, the last one aside, that catches the errors
    /// of what is at `offset`.
    fn catcher_in(&self, chain: &[CommandId], offset: TextSize) -> Option<CommandId> {
        let flow = Flow { model: self.model };
        let outer = &chain[..chain.len().saturating_sub(1)];
        outer.iter().copied().find(|&c| {
            let Some(i) = flow.word_at(c, offset) else {
                return false;
            };
            if !matches!(flow.role(c, i), Some(Role::Arg(ArgType::Script(_)))) {
                return false;
            }
            let shapes = &self.model.commands[c].shapes;
            let literal = |k: usize| shapes.get(k).and_then(|s| s.literal.as_deref());
            match flow.path(c) {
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
}
