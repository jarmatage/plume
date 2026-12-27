//! What every rule gets: the file, its model, the registry, the options and
//! what the file sees of its workspace, and a place to report findings.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use plume_analysis::{
    Command, FileContext, FileModel, Membership, Parsed, Resolved, ScopeId, ScopeKind, Target,
    command_facts, redefined_commands, runs_unread_code,
};
use plume_signatures::Registry;
use plume_syntax::{Dialect, SyntaxKind, SyntaxNode, TextRange, WordShape};

use crate::rules::methods::MethodFacts;
use crate::rules::near_miss::Names;
use crate::rules::rule;
use crate::rules::unknown_command::{Unknown, unknown_names};
use crate::{Diagnostic, Fix, LintOptions, Severity};

pub(crate) struct Ctx<'a> {
    pub text: &'a str,
    pub root: SyntaxNode,
    pub parsed: &'a Parsed,
    pub model: &'a FileModel,
    pub registry: &'a Registry,
    pub options: &'a LintOptions,
    /// What the file sees of its workspace; [`FileContext::standalone`] for
    /// a file checked on its own.
    pub context: &'a FileContext,
    /// What the file's own calls reach, outside a workspace.
    own_calls: Option<FileContext>,
    /// The file's own [`redefined_commands`], found at their first use.
    renamed: OnceCell<BTreeSet<String>>,
    /// [`Ctx::computed_method_calls`], found at their first use.
    computed_methods: OnceCell<HashSet<ScopeId>>,
    /// [`Ctx::reached`], built at its first use.
    reached: OnceCell<HashSet<ScopeId>>,
    /// [`Ctx::runs_unread_code`], found at its first use.
    unread_code: OnceCell<bool>,
    /// [`Ctx::computed_command_names`], found at its first use.
    computed_names: OnceCell<bool>,
    /// What [`methods`](crate::rules::methods) asks of every command of a
    /// scope, gathered at its first use.
    pub(crate) method_facts: MethodFacts<'a>,
    /// What [`Ctx::workspace_proc`] found, by namespace and then name: a
    /// generated file calls a few procs tens of thousands of times.
    procs: RefCell<HashMap<String, HashMap<String, Rc<Resolved>>>>,
    /// The answer for a command that is no call of a proc.
    no_proc: Rc<Resolved>,
    /// [`Ctx::names`], gathered at their first use.
    names: OnceCell<Names>,
    /// [`Ctx::unknown_names`], found at their first use.
    unknown_names: OnceCell<Rc<[Unknown]>>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(
        text: &'a str,
        parsed: &'a Parsed,
        model: &'a FileModel,
        registry: &'a Registry,
        options: &'a LintOptions,
        context: &'a FileContext,
    ) -> Ctx<'a> {
        Ctx {
            text,
            root: parsed.parse.syntax_node(),
            parsed,
            model,
            registry,
            options,
            context,
            own_calls: (context.membership == Membership::Outside
                && (!model.reaching_methods.is_empty() || calls_far_from_methods(model)))
            .then(|| FileContext::of_own_calls(parsed, model, registry)),
            renamed: OnceCell::new(),
            computed_methods: OnceCell::new(),
            reached: OnceCell::new(),
            unread_code: OnceCell::new(),
            computed_names: OnceCell::new(),
            method_facts: MethodFacts::default(),
            procs: RefCell::default(),
            no_proc: Rc::new(Resolved::Nothing),
            names: OnceCell::new(),
            unknown_names: OnceCell::new(),
            diagnostics: Vec::new(),
        }
    }

    /// Report a finding of `rule` with the rule's own severity.
    pub(crate) fn report(
        &mut self,
        rule_name: &'static str,
        range: TextRange,
        message: String,
        fix: Option<Fix>,
    ) {
        let severity = rule(rule_name).map_or(Severity::Warning, |r| r.severity);
        self.report_with_severity(rule_name, severity, range, message, fix);
    }

    /// Report a finding with a severity of its own (`proc-params` reports
    /// invalid parameter lists as errors).
    pub(crate) fn report_with_severity(
        &mut self,
        rule: &'static str,
        severity: Severity,
        range: TextRange,
        message: String,
        fix: Option<Fix>,
    ) {
        debug_assert!(crate::rules::rule(rule).is_some(), "unknown rule {rule:?}");
        debug_assert!(
            fix.as_ref().is_none_or(|f| f
                .edits
                .windows(2)
                .all(|w| w[0].range.end() <= w[1].range.start())),
            "fix edits of {rule} must be sorted and must not overlap"
        );
        if self.options.rules.reports(rule, severity) {
            self.diagnostics.push(Diagnostic {
                rule,
                severity,
                range,
                message,
                fix,
            });
        }
    }

    /// Warn of what is almost surely an error of `rule`, wherever the rule's
    /// errors are reported: a mode may leave out its other warnings.
    pub(crate) fn report_likely_error(
        &mut self,
        rule: &'static str,
        range: TextRange,
        message: String,
    ) {
        if self.options.rules.reports(rule, Severity::Error) {
            self.diagnostics.push(Diagnostic {
                rule,
                severity: Severity::Warning,
                range,
                message,
                fix: None,
            });
        }
    }

    pub(crate) fn into_diagnostics(self) -> Vec<Diagnostic> {
        self.diagnostics
    }

    /// The visible proc of the workspace that a call of `command` runs:
    /// [`FileContext::resolve_command`] for a Tcl command with a literal
    /// name; [`Resolved::Nothing`] for any other, and always outside a
    /// workspace.
    pub(crate) fn workspace_proc(&self, command: &Command) -> Rc<Resolved> {
        let (Some(name), Dialect::Tcl) = (&command.name, command.dialect) else {
            return Rc::clone(&self.no_proc);
        };
        if command.target == Target::Dynamic {
            return Rc::clone(&self.no_proc);
        }
        let namespace = call_namespace(command, name);
        let mut procs = self.procs.borrow_mut();
        if let Some(found) = procs.get(namespace).and_then(|names| names.get(name)) {
            return Rc::clone(found);
        }
        let found = Rc::new(self.context.resolve_command(namespace, name));
        procs
            .entry(namespace.to_owned())
            .or_default()
            .insert(name.clone(), Rc::clone(&found));
        found
    }

    /// The `variable` declarations every visible file makes for the class
    /// of method scope `s`, when the workspace knows them all:
    /// `None` outside a workspace, for a scope that isn't a method of
    /// a class, and for a class created nowhere visible or with a
    /// declaration plume can't read.
    pub(crate) fn class_variables(&self, s: ScopeId) -> Option<Vec<String>> {
        let ScopeKind::Method {
            class: Some(class), ..
        } = &self.model.scopes.get(s)?.kind
        else {
            return None;
        };
        self.context.class("::", &format!("::{class}"))?.variables
    }

    /// The proc, method and lambda scopes with a call that may link names
    /// or run code in them ([`FileContext::call_reaches`]), or call a method
    /// that does through a computed name (`$o m`): of the file's own commands, and of
    /// its possible scripts, by the holder's scope.
    fn reached(&self) -> &HashSet<ScopeId> {
        self.reached.get_or_init(|| {
            let model = self.model;
            let context = self.own_calls.as_ref().unwrap_or(self.context);
            let own = model
                .commands
                .iter()
                .enumerate()
                .filter(|(_, c)| c.target != Target::Signature)
                .map(|(id, c)| (c, c.shapes.as_slice(), model.receiver_class(id)));
            let possible = model
                .possible_commands
                .iter()
                .filter(|c| c.path.is_empty())
                .filter_map(|c| {
                    let holder = model.commands.get(c.holder)?;
                    Some((holder, c.shapes.as_slice(), None))
                });
            let mut reached = HashSet::new();
            for (at, shapes, receiver) in own.chain(possible) {
                if at.placement.foreign
                    || !model.is_proc_like(at.scope)
                    || reached.contains(&at.scope)
                {
                    continue;
                }
                let word = shapes.first().filter(|s| !s.expanded);
                let into_frame = if let Some(name) = word.and_then(WordShape::value) {
                    self.named_call_reaches(context, at, name, shapes)
                } else if let Some(class) = receiver {
                    context
                        .class(&class.namespace, &class.name)
                        .map_or(context.methods_reach_callers(), |c| c.reaches_callers)
                } else {
                    // `$o m`. Of `$f $x`, plume can't tell an object from a
                    // command, and takes it for a command.
                    let method = shapes.get(1).and_then(|s| s.literal.as_deref());
                    word.is_some()
                        && method.is_some_and(|m| {
                            context.untyped_method_reaches(m)
                                || (m == "create"
                                    && context.constructors_reach_callers()
                                    && !creates_canvas_item(shapes))
                        })
                };
                if into_frame {
                    reached.insert(at.scope);
                }
            }
            reached
        })
    }

    /// The variables that a method which a computed call in scope `s` may run
    /// is known to set there ([`FileContext::set_by_methods`]): a call whose
    /// method is computed too (`$o $m`, `{*}$call`). Which method runs can't
    /// be told, so the scope's other names are still checked.
    pub(crate) fn set_by_computed_calls(&self, s: ScopeId) -> Vec<String> {
        let context = self.own_calls.as_ref().unwrap_or(self.context);
        let mut names = context.set_by_methods().peekable();
        if names.peek().is_none() || !self.computed_method_calls().contains(&s) {
            return Vec::new();
        }
        names.map(str::to_owned).collect()
    }

    /// The scopes with a call whose object and method are both computed.
    fn computed_method_calls(&self) -> &HashSet<ScopeId> {
        self.computed_methods.get_or_init(|| {
            let model = self.model;
            let own = model.commands.iter().map(|c| (c, &c.shapes));
            let possible = model
                .possible_commands
                .iter()
                .filter_map(|c| Some((model.commands.get(c.holder)?, &c.shapes)));
            own.chain(possible)
                .filter(|(_, shapes)| {
                    shapes.first().is_some_and(|word| {
                        let method = shapes.get(1).is_some_and(|m| m.value().is_none());
                        word.expanded || (word.value().is_none() && method)
                    })
                })
                .map(|(at, _)| at.scope)
                .collect()
        })
    }

    /// Whether a call of the literal `name`, with these words, by or in
    /// `at` may link names or run code in its frame.
    fn named_call_reaches(
        &self,
        context: &FileContext,
        at: &Command,
        name: &str,
        shapes: &[WordShape],
    ) -> bool {
        let namespace = call_namespace(at, name);
        let computes = shapes.iter().skip(1).any(|s| s.value().is_none());
        // A proc with a bundled command's tail hides it from the parser.
        let bundled = self
            .registry
            .is_bundled(name.strip_prefix("::").unwrap_or(name));
        context.call_reaches(namespace, name, computes)
            && (!bundled || context.may_be_proc(namespace, name))
    }

    /// Whether scope `s` may create variables plume can't see: its
    /// `dynamic_writes`, a call that reaches into it, or a
    /// `class_dependent` method whose class's declarations the workspace
    /// doesn't know.
    pub(crate) fn dynamic_writes(&self, s: ScopeId) -> bool {
        self.model.scopes.get(s).is_some_and(|scope| {
            scope.dynamic_writes
                || self.reached().contains(&s)
                || (scope.class_dependent && self.class_variables(s).is_none())
        })
    }

    /// Whether scope `s` may read variables plume can't see, as
    /// [`Ctx::dynamic_writes`] for `dynamic_reads`.
    pub(crate) fn dynamic_reads(&self, s: ScopeId) -> bool {
        self.model.scopes.get(s).is_some_and(|scope| {
            scope.dynamic_reads
                || self.reached().contains(&s)
                || (scope.class_dependent && self.class_variables(s).is_none())
        })
    }

    /// Whether the file has code plume can't read that may declare class
    /// variables ([`runs_unread_code`]).
    pub(crate) fn runs_unread_code(&self) -> bool {
        *self
            .unread_code
            .get_or_init(|| runs_unread_code(self.model, self.registry))
    }

    /// Whether the file or another visible one may give any command a new
    /// meaning under a name plume can't read
    /// ([`FileContext::computes_command_names`]), so that an object's
    /// command may not be the object's.
    pub(crate) fn computed_command_names(&self) -> bool {
        *self.computed_names.get_or_init(|| {
            self.context.computes_command_names() || command_facts(self.model).unknown_handler
        })
    }

    /// The names in the file's text.
    pub(crate) fn names(&self) -> &Names {
        self.names.get_or_init(|| Names::new(self.text))
    }

    /// The commands and math functions the file calls that nothing defines.
    pub(crate) fn unknown_names(&self) -> Rc<[Unknown]> {
        let found = || unknown_names(self).into();
        Rc::clone(self.unknown_names.get_or_init(found))
    }

    /// Whether a call of `name` by `command` may run a command that
    /// another visible file defines ([`FileContext::knows_command`]).
    pub(crate) fn workspace_knows(&self, command: &Command, name: &str) -> bool {
        self.context
            .knows_command(call_namespace(command, name), name)
    }

    /// Whether `command` calls a bundled command that may be another one: a
    /// visible proc of the workspace may replace it
    /// ([`Ctx::replaced_by_proc`]), or a `rename`, `interp alias` or
    /// `namespace import` gives its name to another command, in the file, in a
    /// visible one, or in one that code plume can't read may load
    /// ([`FileContext::may_be_renamed`]). Its signature still parses
    /// it, but its arguments are the other command's.
    pub(crate) fn replaced_signature(&self, command: &Command) -> bool {
        if command.target != Target::Signature {
            return false;
        }
        let renamed = || {
            command.name.as_deref().is_some_and(|name| {
                let name = name.strip_prefix("::").unwrap_or(name);
                let own = || redefined_commands(self.model, self.registry);
                self.context.may_be_renamed(name) || self.renamed.get_or_init(own).contains(name)
            })
        };
        self.replaced_by_proc(command) || renamed()
    }

    /// Whether `command` calls a bundled command that a visible proc of the
    /// workspace may replace: some other file's proc has its name, or the
    /// visible definitions disagree, or a file that
    /// code plume can't read may load has one
    /// ([`FileContext::may_be_unseen_proc`]).
    fn replaced_by_proc(&self, command: &Command) -> bool {
        if command.target != Target::Signature {
            return false;
        }
        match &*self.workspace_proc(command) {
            Resolved::Proc { in_file: true, .. } => false,
            Resolved::Nothing => command.name.as_deref().is_some_and(|name| {
                self.context
                    .may_be_unseen_proc(name.strip_prefix("::").unwrap_or(name))
            }),
            _ => true,
        }
    }

    /// Whether `command` is in a script that is data passed to a proc, not
    /// code: a script the parser read from a braced word of a call of a
    /// proc (or of another command that isn't a bundled one), or from a
    /// word of a bundled command a visible proc may replace
    /// ([`Ctx::replaced_by_proc`]), outside command substitutions. What an
    /// alias or a renamed command gets is still read as the bundled command's:
    /// one that stands in for `proc` or `if` runs its scripts too.
    pub(crate) fn is_data(&self, command: &Command) -> bool {
        let model = self.model;
        let plan_3 = command.node.ancestors().skip(1).any(|script| {
            script.kind() == SyntaxKind::SCRIPT
                && script.parent().is_some_and(|word| {
                    word.kind() == SyntaxKind::BRACED_WORD
                        && word
                            .parent()
                            .and_then(|c| model.command_at(&c))
                            .is_some_and(|c| model.commands[c].target != Target::Signature)
                })
        });
        if plan_3 {
            return true;
        }
        // A command substitution runs now, whoever gets its result.
        let mut in_subst = false;
        for node in command.node.ancestors().skip(1) {
            match node.kind() {
                SyntaxKind::CMD_SUBST => in_subst = true,
                SyntaxKind::COMMAND => {
                    if !in_subst
                        && model
                            .command_at(&node)
                            .is_some_and(|c| self.replaced_by_proc(&model.commands[c]))
                    {
                        return true;
                    }
                    in_subst = false;
                }
                _ => {}
            }
        }
        false
    }
}

/// Whether a method of the file calls a proc that reaches two frames up or
/// more, as far as asking what its calls reach is worth: some method and some
/// such proc are in it.
fn calls_far_from_methods(model: &FileModel) -> bool {
    model.proc_reach.iter().any(|reach| reach.levels >= 2)
        && model
            .scopes
            .iter()
            .any(|scope| matches!(scope.kind, ScopeKind::Method { .. }))
}

/// The item types of a Tk canvas, whose `create` makes no object.
const CANVAS_ITEMS: [&str; 9] = [
    "arc",
    "bitmap",
    "image",
    "line",
    "oval",
    "polygon",
    "rectangle",
    "text",
    "window",
];

/// Whether `$w create TYPE ...` makes an item of a canvas.
fn creates_canvas_item(shapes: &[WordShape]) -> bool {
    let item = shapes.get(2).and_then(WordShape::value);
    item.is_some_and(|item| CANVAS_ITEMS.contains(&item))
}

/// The namespace a call of `name` by `command` is looked up from: `::` for
/// an absolute name in a namespace plume can't name, which doesn't depend
/// on it.
pub(crate) fn call_namespace<'c>(command: &'c Command, name: &str) -> &'c str {
    if command.namespace.is_empty() && name.starts_with("::") {
        "::"
    } else {
        &command.namespace
    }
}

#[cfg(test)]
mod tests {
    use crate::Applicability;
    use plume_analysis::{analyze, parse_source};
    use plume_syntax::TextSize;

    use super::*;
    use crate::{Edit, RuleSet};

    fn reported(options: &LintOptions, fix: Option<Fix>) -> Vec<Diagnostic> {
        let registry = Registry::bundled();
        let parsed = parse_source("", &registry);
        let model = analyze(&parsed, &registry);
        let context = FileContext::standalone();
        let mut cx = Ctx::new("", &parsed, &model, &registry, options, &context);
        let range = TextRange::empty(TextSize::new(0));
        cx.report("missing-dollar", range, "m".to_owned(), fix);
        cx.into_diagnostics()
    }

    fn edit(start: u32, end: u32) -> Edit {
        Edit {
            range: TextRange::new(start.into(), end.into()),
            replacement: String::new(),
        }
    }

    #[test]
    fn findings_of_disabled_rules_are_dropped() {
        let on = LintOptions::default();
        assert_eq!(reported(&on, None).len(), 1);
        let off = LintOptions {
            rules: RuleSet::only("expr-syntax"),
            ..LintOptions::default()
        };
        assert_eq!(reported(&off, None), []);
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "must be sorted")]
    fn overlapping_fix_edits_are_rejected() {
        let fix = Fix {
            message: "f".to_owned(),
            applicability: Applicability::Safe,
            edits: vec![edit(0, 5), edit(3, 6)],
        };
        reported(&LintOptions::default(), Some(fix));
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "unknown rule")]
    fn unknown_rules_are_rejected() {
        let registry = Registry::bundled();
        let parsed = parse_source("", &registry);
        let model = analyze(&parsed, &registry);
        let options = LintOptions::default();
        let context = FileContext::standalone();
        let mut cx = Ctx::new("", &parsed, &model, &registry, &options, &context);
        cx.report("no-such-rule", TextRange::default(), String::new(), None);
    }
}
