//! The one question that decides whether a rule reports what it found.
//!
//! A doubt is something plume can't see or can't be sure of: code it can't
//! read, a command that may be another one. That another file defines a proc, or
//! that a setting names a variable, is none: then there is no mistake, and the
//! rule doesn't get this far.

use plume_analysis::{Cause, CommandId, ProcId, ScopeId, VarEvent};
use plume_syntax::TextRange;

use super::Ctx;
use super::methods::Called;
use crate::{Fix, Quiet, Severity};

/// What a finding takes for granted. A rule makes one and asks [`Ctx::sure`].
#[derive(Clone, Copy)]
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
    /// The proc that the command calls is the one plume took for it.
    ProcCall(CommandId),
    /// The method or constructor that the command calls is one of the classes
    /// plume took for the object's.
    MethodCall(&'c Called),
    /// The proc is defined whenever the file is loaded.
    Redefinition(ProcId),
    /// The same, and no `return` ends the file before.
    BuiltinRedefinition(ProcId),
    /// Nothing loads the package of the proc that the command calls before it.
    BeforeRequire(CommandId),
    /// Nothing sets the local variable before this read of it.
    UnsetLocal(&'c VarEvent),
    /// No visible file sets the global or namespace variable of this read.
    UnsetGlobal(&'c VarEvent),
    /// Nobody can have meant the variable of this read, whose name is all but
    /// one that the scope sets.
    MisspelledVariable(&'c VarEvent),
    /// The `unset` in the first event holds until the read in the second.
    UnsetAbove(&'c VarEvent, &'c VarEvent),
    /// The variable of this read, set on some paths, isn't on every path.
    PossiblyUnset(&'c VarEvent),
    /// Nothing reads the variable of the body.
    UnusedVariable(ScopeId, &'c str),
    /// Nothing uses the parameter of the body.
    UnusedParameter(ScopeId, &'c str),
    /// Nothing defines the math function that an expression of the command
    /// calls.
    UnknownFunction(CommandId, &'c str),
    /// Nothing defines the command that this one calls.
    UnknownCommand(CommandId),
    /// Nobody can have meant the command that this one calls, a name that is
    /// all but a known one's: code plume can't see is unlikely to define it.
    MisspelledCommand(CommandId),
    /// The `else` that this command starts with belongs to an `if`.
    StrayElse(CommandId),
}

/// Declares [`Doubt`] and the name of each of its variants.
macro_rules! doubts {
    ($($(#[$doc:meta])* $variant:ident $(($($cause:ty),*))? = $name:literal,)*) => {
        /// Why plume isn't sure of a [`Claim`], with the command or the text of
        /// the file that is the cause, where there is one.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Doubt {
            $($(#[$doc])* $variant $(($($cause),*))?,)*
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
    /// Another file defines the proc too.
    OtherDefinition = "other-definition",
    /// This command runs in another interpreter.
    OtherInterpreter(CommandId) = "other-interpreter",
    /// A `{*}` gives the call words plume can't see.
    ExpandedWords = "expanded-words",
    /// Some part of the class isn't visible.
    ClassIncomplete = "class-incomplete",
    /// The class, or an object that may be this one, has methods of its own.
    OwnMethods = "own-methods",
    /// The variable may hold another object than the one the scope gives it.
    Retyped = "retyped",
    /// The name of the class or object may be another command's.
    OtherCommand = "other-command",
    /// This command only runs when one around it lets it.
    Conditional(CommandId) = "conditional",
    /// The script of the file may end at this command.
    AfterReturn(CommandId) = "after-return",
    /// This code may load any package; without a range, that of another file.
    AnythingLoaded(Option<TextRange>) = "anything-loaded",
    /// The scope may set or read variables that plume can't see.
    UnseenVariables(Cause) = "unseen-variables",
    /// The class of the method may declare variables that plume can't see.
    ClassUnknown = "class-unknown",
    /// Other files may set globals that plume can't see.
    GlobalsUnknown = "globals-unknown",
    /// This code may set the variable.
    PossiblySet(TextRange) = "possibly-set",
    /// This command asks `info exists` for the variable.
    Tested(TextRange) = "tested",
    /// This command asks `info exists`, maybe for one that is set with it.
    Guarded(TextRange) = "guarded",
    /// This command may set the variable together with one that is tested.
    SetTogether(CommandId) = "set-together",
    /// This `dict with` may set the variable.
    DictWith(CommandId) = "dict-with",
    /// Another file has a global of the name.
    NamedElsewhere = "named-elsewhere",
    /// A proc may set the variable in its caller.
    SetInCallers = "set-in-callers",
    /// The file runs in a proc, which has variables of its own.
    SourcedInProc = "sourced-in-proc",
    /// This code may set the variable after it is unset.
    SetAgain(TextRange) = "set-again",
    /// This code may read the variable.
    MayBeRead(TextRange) = "may-be-read",
    /// This command may be a proc that reads the variable of its caller.
    LinkedByCallee(CommandId) = "linked-by-callee",
    /// This command makes every call valid, or defines a command under a name
    /// plume can't read; without one, a command of another file.
    UnknownHandler(Option<CommandId>) = "unknown-handler",
    /// Another file may define commands plume can't see.
    CommandsUnknowable = "commands-unknowable",
    /// The second command, which may define commands plume can't see, comes
    /// before the first, or may before its body runs.
    AfterStop(CommandId, CommandId) = "after-stop",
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
            Claim::ProcCall(id) => self.proc_call(id),
            Claim::MethodCall(called) => called.sure(),
            Claim::Redefinition(id) => self.unconditional(self.model.procs[id].command),
            Claim::BuiltinRedefinition(id) => self.loaded_as_far_as(self.model.procs[id].command),
            Claim::BeforeRequire(id) => self.before_require(id),
            Claim::UnsetLocal(read) => self.unset_local(read),
            Claim::UnsetGlobal(read) => self.unset_global(read),
            Claim::MisspelledVariable(read) => self.misspelled_variable(read),
            Claim::UnsetAbove(unset, read) => self.unset_above(unset, read),
            Claim::PossiblyUnset(read) => self.possibly_unset(read),
            Claim::UnusedVariable(s, name) => self.unused_variable(s, name),
            Claim::UnusedParameter(s, name) => self.unused_parameter(s, name),
            Claim::UnknownFunction(id, name) => self.unknown_function(id, name),
            Claim::UnknownCommand(id) => self.unknown_command(id),
            Claim::MisspelledCommand(id) => self.misspelled_command(id),
            Claim::StrayElse(id) => self.stray_else(id),
        }
    }

    /// Whether a rule needs to look for the mistake that rests on `claim`: it
    /// would be reported, or the reason why not. For a mistake that costs
    /// more to find than the claim does to ask.
    pub(crate) fn worth_finding(&self, claim: &Claim) -> bool {
        self.explains() || self.sure(claim).is_ok()
    }

    /// Reports a finding of `rule` with the rule's own severity if plume is
    /// sure of `claim`, and else keeps the doubt. Tells whether it is sure.
    pub(crate) fn report_if_sure(
        &mut self,
        claim: &Claim,
        rule: &'static str,
        range: TextRange,
        message: impl FnOnce() -> String,
        fix: Option<Fix>,
    ) -> bool {
        match self.sure(claim) {
            Ok(()) => {
                self.report(rule, range, message(), fix);
                true
            }
            Err(doubt) => {
                let severity = crate::rule(rule).map_or(Severity::Warning, |r| r.severity);
                self.quiet(rule, severity, range, message, doubt);
                false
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
        if self.options.rules.reports(rule, severity) {
            self.keep(rule, severity, range, message, doubt);
        }
    }

    /// [`Ctx::quiet`] for a finding of [`Ctx::report_likely_error`].
    pub(crate) fn quiet_likely_error(
        &mut self,
        rule: &'static str,
        range: TextRange,
        message: impl FnOnce() -> String,
        doubt: Doubt,
    ) {
        if self.options.rules.reports(rule, Severity::Error) {
            self.keep(rule, Severity::Warning, range, message, doubt);
        }
    }

    fn keep(
        &mut self,
        rule: &'static str,
        severity: Severity,
        range: TextRange,
        message: impl FnOnce() -> String,
        doubt: Doubt,
    ) {
        if self.quiet.is_none() {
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
            Doubt::OtherDefinition => "another file defines the proc too".to_owned(),
            Doubt::OtherInterpreter(id) => self.why_foreign(id),
            Doubt::ExpandedWords => {
                "a \"{*}\" gives the call words that plume can't see".to_owned()
            }
            Doubt::ClassIncomplete => "plume doesn't see the whole class".to_owned(),
            Doubt::OwnMethods => {
                "a script gives the class or an object methods of its own".to_owned()
            }
            Doubt::Retyped => "other code may set the variable to another object".to_owned(),
            Doubt::OtherCommand => {
                "a proc or another command may have the name of the class or object".to_owned()
            }
            Doubt::Conditional(id) => self.why_conditional(id),
            Doubt::AfterReturn(id) => {
                format!(
                    "the file may end at the \"return\" on line {}",
                    self.line_of(id)
                )
            }
            Doubt::AnythingLoaded(Some(range)) => {
                format!("line {} may load any package", self.line(range))
            }
            Doubt::AnythingLoaded(None) => {
                "a file that loads this one may load any package before".to_owned()
            }
            Doubt::UnseenVariables(cause) => self.why_unseen(cause),
            Doubt::ClassUnknown => "the class may have variables that plume can't see".to_owned(),
            Doubt::GlobalsUnknown => "plume doesn't see every script that may set it".to_owned(),
            Doubt::PossiblySet(range) => format!("line {} may set it", self.line(range)),
            Doubt::Tested(range) => {
                format!("line {} asks whether it exists", self.line(range))
            }
            Doubt::Guarded(range) => {
                format!("line {} asks whether a variable exists", self.line(range))
            }
            Doubt::SetTogether(id) => format!(
                "{} on line {} may set it with the variable that is tested",
                self.called(id),
                self.line_of(id)
            ),
            Doubt::DictWith(id) => format!(
                "line {} sets a variable for each key of a dictionary",
                self.line_of(id)
            ),
            Doubt::NamedElsewhere => "another file has a variable of this name".to_owned(),
            Doubt::SetInCallers => "a proc may set it in its caller".to_owned(),
            Doubt::SourcedInProc => "a proc sources this file, and may set it".to_owned(),
            Doubt::SetAgain(range) => {
                format!("line {} may set it after that", self.line(range))
            }
            Doubt::MayBeRead(range) => {
                format!("line {} may read it", self.line(range))
            }
            Doubt::LinkedByCallee(id) => format!(
                "line {} calls {}, which may read it",
                self.line_of(id),
                self.called(id)
            ),
            Doubt::UnknownHandler(Some(id)) => {
                format!("line {} may make any command valid", self.line_of(id))
            }
            Doubt::UnknownHandler(None) => "another file may make any command valid".to_owned(),
            Doubt::CommandsUnknowable => {
                "another file loads code that plume can't read, which may define it".to_owned()
            }
            Doubt::AfterStop(id, stop) => self.why_stopped(id, stop),
            Doubt::FunctionDefined => "a script may define the function".to_owned(),
        }
    }

    /// The line that command `id` starts on.
    pub(super) fn line_of(&self, id: CommandId) -> u32 {
        self.line(self.model.commands[id].node.text_range())
    }

    /// The name of command `id`, in quotes.
    pub(super) fn called(&self, id: CommandId) -> String {
        match &self.model.commands[id].name {
            Some(name) => format!("\"{name}\""),
            None => "a computed command".to_owned(),
        }
    }
}
