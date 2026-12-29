//! What every rule gets: the file, its model, the registry, the options and
//! what the file sees of its workspace, and a place to report findings.
//!
//! What makes plume stay quiet is in the child modules. A rule finds a mistake,
//! says what it takes for granted with a [`Claim`], and gets a [`Doubt`] back
//! when plume can't be sure of it.

mod commands;
mod doubt;
mod methods;
mod runs;
mod scopes;
mod tokens;
mod variables;

pub use doubt::DOUBTS;
pub(crate) use doubt::{Claim, Doubt};
pub(crate) use methods::Call;
pub(crate) use scopes::{ScopeNames, SetBy};
pub(crate) use tokens::Tokens;
pub(crate) use variables::may_use;

use methods::MethodFacts;
use scopes::Declared;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use plume_analysis::{
    Command, CommandFacts, CommandId, FileContext, FileModel, Membership, MissingPackage,
    MissingSource, Parsed, Resolved, ScopeId, ScopeKind, Target, runs_unread_code,
};
use plume_signatures::Registry;
use plume_syntax::{Dialect, LineIndex, SyntaxNode, TextRange, WordShape};

use crate::rules::near_miss::Names;
use crate::rules::rule;
use crate::rules::trailing_whitespace;
use crate::rules::unknown_command::{Unknown, unknown_names};
use crate::{Diagnostic, Fix, LintOptions, Quiet, Severity};

pub(crate) struct Ctx<'a> {
    pub text: &'a str,
    pub root: SyntaxNode,
    pub parsed: &'a Parsed,
    pub model: &'a FileModel,
    pub registry: &'a Registry,
    pub options: &'a LintOptions,
    /// What the file sees of its workspace; [`FileContext::standalone`] for
    /// a file checked on its own.
    context: &'a FileContext,
    /// What the file's own calls reach, outside a workspace.
    own_calls: Option<FileContext>,
    /// The file's own [`redefined_commands`], found at their first use.
    renamed: OnceCell<BTreeSet<String>>,
    /// [`Ctx::computed_method_calls`], found at their first use.
    computed_methods: OnceCell<HashSet<ScopeId>>,
    /// [`Ctx::reached`], built at its first use.
    reached: OnceCell<HashMap<ScopeId, CommandId>>,
    /// [`Ctx::runs_unread_code`], found at its first use.
    unread_code: OnceCell<bool>,
    /// [`Ctx::computed_command_names`], found at its first use.
    computed_names: OnceCell<bool>,
    /// What [`Ctx::method_call`] asks of every command of a scope, gathered at
    /// its first use.
    method_facts: MethodFacts<'a>,
    /// The first command that may end the file's script early, found at its
    /// first use.
    early_return: OnceCell<Option<CommandId>>,
    /// What [`Ctx::workspace_proc`] found, by namespace and then name: a
    /// generated file calls a few procs tens of thousands of times.
    procs: RefCell<HashMap<String, HashMap<String, Rc<Resolved>>>>,
    /// The answer for a command that is no call of a proc.
    no_proc: Rc<Resolved>,
    /// [`Ctx::names`], gathered at their first use.
    names: OnceCell<Names>,
    /// [`Ctx::unknown_names`], found at their first use.
    unknown_names: OnceCell<Rc<[Unknown]>>,
    /// What the file says of its commands, gathered at its first use.
    commands: OnceCell<CommandFacts>,
    /// [`Ctx::first_stop`], found at its first use.
    first_stop: OnceCell<Option<CommandId>>,
    /// [`Ctx::asks_for_command`]'s names, gathered at their first use.
    asked_for: OnceCell<HashSet<&'a str>>,
    /// The math functions the file may define, gathered at their first use.
    functions: OnceCell<HashSet<String>>,
    /// [`Ctx::scopes`], gathered at their first use.
    scopes: OnceCell<Rc<[ScopeNames<'a>]>>,
    /// What [`Ctx::declared`] found.
    declared: RefCell<HashMap<ScopeId, Rc<Declared<'a>>>>,
    /// The commands of each body that plume knows nothing about, in source
    /// order, found at their first use.
    unknown_calls: OnceCell<HashMap<ScopeId, Vec<CommandId>>>,
    /// [`Ctx::computed_calls`], found at their first use.
    computed_calls: OnceCell<HashMap<ScopeId, CommandId>>,
    /// The `unset` that [`Ctx::stays_unset`] was last asked about, and its
    /// answer.
    set_again: Cell<Option<(TextRange, Option<Doubt>)>>,
    /// [`Ctx::tokens`], gathered at their first use.
    tokens: OnceCell<Rc<Tokens>>,
    /// The variables that the text may name in SQL, found at their first use.
    bound_names: OnceCell<HashMap<&'a str, Vec<TextRange>>>,
    /// What the file says of its own commands, outside a workspace, found at the
    /// first use.
    own_commands: OnceCell<FileContext>,
    /// The lines of the text, for the reasons.
    lines: OnceCell<LineIndex>,
    diagnostics: Vec<Diagnostic>,
    /// Where a rule stayed quiet; `None` when nobody asks.
    quiet: Option<Vec<Quiet>>,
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
            early_return: OnceCell::new(),
            procs: RefCell::default(),
            no_proc: Rc::new(Resolved::Nothing),
            names: OnceCell::new(),
            unknown_names: OnceCell::new(),
            commands: OnceCell::new(),
            first_stop: OnceCell::new(),
            asked_for: OnceCell::new(),
            functions: OnceCell::new(),
            scopes: OnceCell::new(),
            declared: RefCell::default(),
            unknown_calls: OnceCell::new(),
            computed_calls: OnceCell::new(),
            set_again: Cell::new(None),
            tokens: OnceCell::new(),
            bound_names: OnceCell::new(),
            own_commands: OnceCell::new(),
            lines: OnceCell::new(),
            diagnostics: Vec::new(),
            quiet: None,
        }
    }

    /// Keep the reasons why the rules stay quiet, too.
    pub(crate) fn explaining(mut self) -> Ctx<'a> {
        self.quiet = Some(Vec::new());
        self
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

    /// Whether the places where a rule stays quiet are kept.
    pub(crate) fn explains(&self) -> bool {
        self.quiet.is_some()
    }

    /// What the rules that read the tree look for, found in one walk.
    pub(crate) fn tokens(&self) -> Rc<Tokens> {
        let tokens = self.tokens.get_or_init(|| {
            let blanks = self.options.rules.contains(trailing_whitespace::RULE);
            Rc::new(Tokens::of(&self.root, blanks))
        });
        Rc::clone(tokens)
    }

    /// [`Ctx::tokens`], if a rule has asked for them.
    pub(crate) fn tokens_found(&self) -> Option<Rc<Tokens>> {
        self.tokens.get().cloned()
    }

    /// The findings, and the places where a rule stayed quiet: one for each
    /// rule and range, and none where the rule reported something after all. The
    /// last reason counts: a rule that isn't sure of a mistake may go on to a
    /// surer sign of one.
    pub(crate) fn into_findings(self) -> (Vec<Diagnostic>, Vec<Quiet>) {
        let mut quiet = self.quiet.unwrap_or_default();
        if !quiet.is_empty() {
            let reported = self.diagnostics.iter().map(|d| (d.rule, d.range));
            let mut seen: HashSet<_> = reported.collect();
            quiet.reverse();
            quiet.retain(|q| seen.insert((q.rule, q.range)));
            quiet.reverse();
        }
        (self.diagnostics, quiet)
    }

    /// The line of the start of `range`, from 1.
    fn line(&self, range: TextRange) -> u32 {
        let lines = self.lines.get_or_init(|| LineIndex::new(self.text));
        lines.line_col(range.start()).line + 1
    }

    /// The files that the file's `source`s name and that don't exist.
    pub(crate) fn missing_sources(&self) -> &'a [MissingSource] {
        &self.context.missing_sources
    }

    /// The file's `package require`s that find no package.
    pub(crate) fn missing_packages(&self) -> &'a [MissingPackage] {
        &self.context.missing_packages
    }

    /// Whether another visible file calls a command with the tail `name` that
    /// no visible file has a proc for.
    pub(crate) fn called_elsewhere(&self, name: &str) -> bool {
        self.context.called_elsewhere(name)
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

    /// The proc, method and lambda scopes with a call that may link names
    /// or run code in them ([`FileContext::call_reaches`]), or call a method
    /// that does through a computed name (`$o m`), each with the first such
    /// call: of the file's own commands, and of its possible scripts, by the
    /// holder.
    fn reached(&self) -> &HashMap<ScopeId, CommandId> {
        self.reached.get_or_init(|| {
            let model = self.model;
            let context = self.own_calls.as_ref().unwrap_or(self.context);
            let own = model
                .commands
                .iter()
                .enumerate()
                .filter(|(_, c)| c.target != Target::Signature)
                .map(|(id, c)| (id, c.shapes.as_slice(), model.receiver_class(id)));
            let possible = model
                .possible_commands
                .iter()
                .filter(|c| c.path.is_empty())
                .map(|c| (c.holder, c.shapes.as_slice(), None));
            let mut reached = HashMap::new();
            for (id, shapes, receiver) in own.chain(possible) {
                let at = &model.commands[id];
                if at.placement.foreign
                    || !model.is_proc_like(at.scope)
                    || reached.contains_key(&at.scope)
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
                    reached.insert(at.scope, id);
                }
            }
            reached
        })
    }

    /// The variables that a method which a computed call in scope `s` may run
    /// is known to set there ([`FileContext::set_by_methods`]): a call whose
    /// method is computed too (`$o $m`, `{*}$call`). Which method runs can't
    /// be told, so the scope's other names are still checked.
    fn set_by_computed_calls(&self, s: ScopeId) -> Vec<String> {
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

    /// Whether the file has code plume can't read that may declare class
    /// variables ([`runs_unread_code`]).
    fn runs_unread_code(&self) -> bool {
        *self
            .unread_code
            .get_or_init(|| runs_unread_code(self.model, self.registry))
    }

    /// Whether the file or another visible one may give any command a new
    /// meaning under a name plume can't read
    /// ([`FileContext::computes_command_names`]), so that an object's
    /// command may not be the object's.
    fn computed_command_names(&self) -> bool {
        *self.computed_names.get_or_init(|| {
            self.context.computes_command_names() || self.command_facts().unknown_handler.is_some()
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
fn call_namespace<'c>(command: &'c Command, name: &str) -> &'c str {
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
        cx.into_findings().0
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
