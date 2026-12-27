//! The one question that decides whether a rule reports what it found.
//!
//! A doubt is something plume can't see or can't be sure of: code it can't
//! read, a command that may be another one. That another file defines a proc, or
//! that a setting names a variable, is none: then there is no mistake, and the
//! rule doesn't get this far.

use plume_analysis::CommandId;
use plume_syntax::TextRange;

use super::Ctx;
use crate::{Fix, Quiet, Severity};

/// What a finding takes for granted. A rule makes one and asks [`Ctx::sure`].
#[derive(Debug, Clone, Copy)]
pub(crate) enum Claim<'c> {
    /// The command is the bundled one of its name.
    Bundled(CommandId),
    /// It is, and its subcommands are the bundled ones.
    Subcommand(CommandId),
    /// What is wrong with a word of the command is an error of the script: the
    /// command is the bundled one, it is code, and nothing catches its errors,
    /// which a script may be after.
    Argument(CommandId),
    /// The same, and the math function that an expression of the command calls
    /// is the bundled one.
    FunctionCall(CommandId, &'c str),
}

/// Declares [`Doubt`] and the name of each of its variants.
macro_rules! doubts {
    ($($(#[$doc:meta])* $variant:ident $(($cause:ty))? = $name:literal,)*) => {
        /// Why plume isn't sure of a [`Claim`], with the command or the text of
        /// the file that is the cause, where there is one.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Doubt {
            $($(#[$doc])* $variant $(($cause))?,)*
        }

        /// The name of every reason that [`explain_in`](crate::explain_in) may
        /// give.
        pub const DOUBTS: &[&str] = &[$($name),*];

        impl Doubt {
            fn name(self) -> &'static str {
                match self {
                    $(Doubt::$variant { .. } => $name,)*
                }
            }
        }
    };
}

doubts! {
    /// The bundled command that this command calls may be another one.
    Replaced(CommandId) = "replaced",
    /// The ensemble that this command calls may have other subcommands.
    Reconfigured(CommandId) = "reconfigured",
    /// The code is in a braced word of this command, which may not run it.
    Data(CommandId) = "data",
    /// This command catches the error.
    Caught(CommandId) = "caught",
    /// Something may define the math function.
    FunctionDefined = "function-defined",
}

impl Ctx<'_> {
    /// Whether plume is sure of `claim`: the finding that rests on it is
    /// reported only then.
    pub(crate) fn sure(&self, claim: &Claim) -> Result<(), Doubt> {
        match *claim {
            Claim::Bundled(id) => self.bundled(id),
            Claim::Subcommand(id) => self.subcommand(id),
            Claim::Argument(id) => self.argument(id),
            Claim::FunctionCall(id, name) => self.function_call(id, name),
        }
    }

    /// Reports a finding of `rule` with the rule's own severity if plume is
    /// sure of `claim`, and else keeps the doubt.
    pub(crate) fn report_if_sure(
        &mut self,
        claim: &Claim,
        rule: &'static str,
        range: TextRange,
        message: impl FnOnce() -> String,
        fix: Option<Fix>,
    ) {
        match self.sure(claim) {
            Ok(()) => self.report(rule, range, message(), fix),
            Err(doubt) => {
                let severity = crate::rule(rule).map_or(Severity::Warning, |r| r.severity);
                self.quiet(rule, severity, range, message, doubt);
            }
        }
    }

    /// Keeps the place where `rule` would have reported `message` but for
    /// `doubt`, if anyone asks for the reasons and the finding would be shown.
    pub(crate) fn quiet(
        &mut self,
        rule: &'static str,
        severity: Severity,
        range: TextRange,
        message: impl FnOnce() -> String,
        doubt: Doubt,
    ) {
        if self.quiet.is_none() || !self.options.rules.reports(rule, severity) {
            return;
        }
        let quiet = Quiet {
            rule,
            severity,
            range,
            message: message(),
            doubt: doubt.name(),
            reason: self.reason(doubt),
        };
        self.quiet.get_or_insert_default().push(quiet);
    }

    /// `doubt` for people, with the line of its cause.
    fn reason(&self, doubt: Doubt) -> String {
        match doubt {
            Doubt::Replaced(id) => self.why_replaced(id),
            Doubt::Reconfigured(id) => {
                let name = self.called(id);
                format!("a script may give {name} other subcommands")
            }
            Doubt::Data(id) => format!(
                "it is in an argument of {} on line {}, which may not run it",
                self.called(id),
                self.line_of(id)
            ),
            Doubt::Caught(id) => {
                format!(
                    "{} on line {} catches the error",
                    self.called(id),
                    self.line_of(id)
                )
            }
            Doubt::FunctionDefined => "a script may define the function".to_owned(),
        }
    }

    /// The line that command `id` starts on.
    fn line_of(&self, id: CommandId) -> u32 {
        self.line(self.model.commands[id].node.text_range())
    }

    /// The name of command `id`, in quotes.
    fn called(&self, id: CommandId) -> String {
        match &self.model.commands[id].name {
            Some(name) => format!("\"{name}\""),
            None => "a computed command".to_owned(),
        }
    }
}
