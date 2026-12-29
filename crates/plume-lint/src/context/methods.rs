//! The `TclOO` method or constructor a command calls, the classes that answer
//! it, and why it may not be theirs.

use std::cell::OnceCell;
use std::collections::HashMap;

use plume_analysis::{
    ClassView, Command, CommandId, GlobalWriters, ScopeId, ScopeKind, Target, var_name_parts,
};
use plume_syntax::{Dialect, SyntaxElement, SyntaxKind};

use super::{Ctx, Doubt, call_namespace};

/// What typing a receiver takes from the whole file, gathered once: asked
/// for each receiver, it took time in the square of the calls.
#[derive(Default)]
pub(crate) struct MethodFacts<'a> {
    /// The scopes that may write a global or namespace variable, for
    /// [`may_retype`].
    writers: OnceCell<GlobalWriters<'a>>,
    /// The commands of each scope that may run code in its frame for
    /// [`runs_caller_code`].
    runners: OnceCell<HashMap<ScopeId, Few>>,
}

/// The first two distinct items: enough to tell whether there is one other
/// than a given one.
#[derive(Default)]
struct Few([Option<usize>; 2]);

impl Few {
    fn add(&mut self, item: usize) {
        match self.0 {
            [None, _] => self.0[0] = Some(item),
            [Some(first), None] if first != item => self.0[1] = Some(item),
            _ => {}
        }
    }

    fn full(&self) -> bool {
        self.0[1].is_some()
    }

    fn other_than(&self, item: Option<usize>) -> bool {
        self.0.iter().flatten().any(|&held| Some(held) != item)
    }
}

/// A call of a method or a constructor, and what plume doubts of it.
pub(crate) struct Called {
    pub(crate) call: Call,
    /// Why another method may run than the one that the classes show.
    doubt: Option<Doubt>,
}

impl Called {
    /// Whether the classes the call names are those of the object, and shown
    /// whole.
    pub(super) fn sure(&self) -> Result<(), Doubt> {
        self.doubt.map_or(Ok(()), Err)
    }
}

/// What a command calls of the visible classes.
pub(crate) enum Call {
    /// `my m …`, `$o m …` or `obj m …`.
    Method {
        /// The classes the object may be an instance of; the first is the
        /// one the call names.
        classes: Vec<ClassView>,
        /// Word 0 as written: `my`, `$o`, `obj`.
        receiver: String,
        method: String,
        /// The index of the method word.
        method_word: usize,
        /// The call comes from outside the object, so it can only call
        /// exported methods.
        external: bool,
    },
    /// `C new …` or `C create NAME …`.
    Construct {
        class: ClassView,
        /// The words up to `new`, or up to `NAME`, joined with spaces.
        prefix: String,
        /// How many words those are.
        words: usize,
    },
}

/// The first doubt about a call. Without anyone to ask for it, the first one
/// ends the search: looking a class up copies it.
struct Doubts {
    first: Option<Doubt>,
    explains: bool,
}

impl Doubts {
    fn add(&mut self, doubt: Doubt) -> Option<()> {
        self.first.get_or_insert(doubt);
        self.explains.then_some(())
    }

    fn check(&mut self, sure: Result<(), Doubt>) -> Option<()> {
        match sure {
            Ok(()) => Some(()),
            Err(doubt) => self.add(doubt),
        }
    }
}

impl Ctx<'_> {
    /// The method or constructor command `id` calls, for a command with a
    /// literal method word:
    /// - `my m …` (the bundled `my`) in a method of class `C`: `C` and its
    ///   visible subclasses;
    /// - `$o m …` with a typed receiver and `obj m …` of
    ///   a visible object: the receiver's class;
    /// - `C new …` and `C create NAME …` of a visible class.
    ///
    /// It is in doubt when a class it may reach isn't `complete`, or a
    /// visible proc, `rename` or `interp alias` may make its name another
    /// command, and so are `$o` and a named object or class
    /// where a visible command is made under a computed name
    /// ([`Ctx::computed_command_names`]); a class object with methods of its
    /// own; and, for `my` and `$o`, any object with methods of its own.
    /// `None` for a call in doubt too, unless the places where a rule stays
    /// quiet are kept.
    pub(crate) fn method_call(&self, id: CommandId) -> Option<Called> {
        let command = &self.model.commands[id];
        if command.dialect != Dialect::Tcl
            || command.words.len() < 2
            || command.shapes.iter().take(2).any(|s| s.expanded)
        {
            return None;
        }
        let word = command.shapes[1].literal.as_deref()?;
        let doubts = &mut Doubts {
            first: None,
            explains: self.explains(),
        };
        doubts.check(self.here(id))?;
        if command.shapes.iter().any(|s| s.expanded) {
            doubts.add(Doubt::ExpandedWords)?;
        }
        let call = match command.target {
            Target::Signature => my_call(self, id, word, doubts)?,
            Target::Dynamic => receiver_call(self, id, word, doubts)?,
            Target::Unknown => named_call(self, command, word, doubts)?,
            Target::Proc(_) => return None,
        };
        let complete = match &call {
            Call::Method { classes, .. } => classes.iter().all(|c| c.complete),
            Call::Construct { class, .. } => class.complete,
        };
        if !complete {
            doubts.add(Doubt::ClassIncomplete)?;
        }
        // A script that is data passed to a proc doesn't run here.
        doubts.check(self.code(id))?;
        Some(Called {
            call,
            doubt: doubts.first,
        })
    }
}

/// `my m …` in a method body of a class.
fn my_call(cx: &Ctx, id: CommandId, method: &str, doubts: &mut Doubts) -> Option<Call> {
    let command = &cx.model.commands[id];
    if command.name.as_deref() != Some("my") {
        return None;
    }
    let ScopeKind::Method {
        class: Some(class), ..
    } = &cx.model.scopes.get(command.scope)?.kind
    else {
        return None;
    };
    doubts.check(cx.bundled(id))?;
    if cx.context.objects_objdefined() {
        doubts.add(Doubt::OwnMethods)?;
    }
    let view = cx.context.class("::", &format!("::{class}"))?;
    let mut classes = Vec::with_capacity(view.subclasses.len() + 1);
    for subclass in &view.subclasses {
        classes.push(cx.context.class("::", &format!("::{subclass}"))?);
    }
    classes.insert(0, view);
    Some(Call::Method {
        classes,
        receiver: "my".to_owned(),
        method: method.to_owned(),
        method_word: 1,
        external: false,
    })
}

/// `$o m …` with a receiver [`FileModel::receiver_class`] types.
///
/// [`FileModel::receiver_class`]: plume_analysis::FileModel::receiver_class
fn receiver_call(cx: &Ctx, id: CommandId, method: &str, doubts: &mut Doubts) -> Option<Call> {
    let command = &cx.model.commands[id];
    let class = cx.model.receiver_class(id)?;
    let variable = receiver_variable(command)?;
    if (!cx.model.is_proc_like(command.scope) && may_retype(cx, command.scope, &variable))
        || runs_caller_code(cx, command)
    {
        doubts.add(Doubt::Retyped)?;
    }
    doubts.check(cx.unhandled())?;
    if cx.context.objects_objdefined() {
        doubts.add(Doubt::OwnMethods)?;
    }
    let view = made_by(cx, &class.namespace, &class.name, doubts)?;
    Some(Call::Method {
        classes: vec![view],
        receiver: command.words[0].text().to_string(),
        method: method.to_owned(),
        method_word: 1,
        external: true,
    })
}

/// `obj m …` of a visible object, or `C new …` / `C create NAME …` of a
/// visible class.
fn named_call(cx: &Ctx, command: &Command, word: &str, doubts: &mut Doubts) -> Option<Call> {
    let name = command.name.as_deref()?;
    if cx.context.may_be_other_command(name) {
        doubts.add(Doubt::OtherCommand)?;
    }
    doubts.check(cx.unhandled())?;
    let namespace = call_namespace(command, name);
    if matches!(word, "new" | "create") {
        if let Some(class) = made_by(cx, namespace, name, doubts) {
            let words = if word == "new" { 2 } else { 3 };
            let prefix: Option<Vec<&str>> = (0..words)
                .map(|i| command.shapes.get(i).and_then(|s| s.literal.as_deref()))
                .collect();
            return Some(Call::Construct {
                class,
                prefix: prefix?.join(" "),
                words,
            });
        }
        if cx.context.class(namespace, name).is_some() {
            return None;
        }
    }
    let key = cx.context.object_class(namespace, name)?;
    let view = made_by(cx, "::", &format!("::{key}"), doubts)?;
    Some(Call::Method {
        classes: vec![view],
        receiver: name.to_owned(),
        method: word.to_owned(),
        method_word: 1,
        external: true,
    })
}

/// The visible class `name` in `namespace` names. It is in doubt that its
/// `new` and `create` make its instances when a visible proc or `rename` may
/// make the name another command, or the class object has methods
/// of its own.
fn made_by(cx: &Ctx, namespace: &str, name: &str, doubts: &mut Doubts) -> Option<ClassView> {
    if cx.context.may_be_other_command(name) {
        doubts.add(Doubt::OtherCommand)?;
    }
    if cx.context.objdefined(name) {
        doubts.add(Doubt::OwnMethods)?;
    }
    cx.context.class(namespace, name)
}

/// [`made_by`], if it isn't in doubt.
fn surely_made_by(cx: &Ctx, namespace: &str, name: &str) -> Option<ClassView> {
    let doubts = &mut Doubts {
        first: None,
        explains: false,
    };
    made_by(cx, namespace, name, doubts)
}

/// The variable word 0 of `command` is exactly `$v` of.
fn receiver_variable(command: &Command) -> Option<String> {
    let subst = command.words.first()?.children().next()?;
    if subst.kind() != SyntaxKind::VAR_SUBST {
        return None;
    }
    let token = subst
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    var_name_parts(token.text()).map(|(base, _)| base)
}

/// Whether the variable `name` of scope `s`, a global or namespace scope,
/// may be written outside it, so that its class isn't the one its own
/// writes give it: in a frame plume can't name, by another
/// visible file, through a link or a qualified name, by code plume can't
/// see, or by another global or namespace scope of the file (a namespace
/// body's `set v` writes a global `v` that exists).
fn may_retype(cx: &Ctx, s: ScopeId, name: &str) -> bool {
    let named = match cx.model.scopes.get(s).map(|scope| &scope.kind) {
        Some(ScopeKind::Global) => true,
        Some(ScopeKind::Namespace(ns)) => !ns.is_empty(),
        _ => false,
    };
    if !named || cx.context.global_written_elsewhere(name) {
        return true;
    }
    cx.method_facts
        .writers
        .get_or_init(|| GlobalWriters::of(cx.model))
        .outside(name, s)
}

/// Whether another command of `command`'s scope may run a method that
/// links names or runs code in that scope's frame, and so may retype the
/// receiver. Only when some visible method reaches into its
/// caller; then a call of a method or constructor of a class whose
/// hierarchy has such a method counts, and so does any call whose class
/// plume can't tell: an untyped `$x m`, `my m`, or a command another
/// visible file may define.
fn runs_caller_code(cx: &Ctx, command: &Command) -> bool {
    if !cx.context.methods_reach_callers() {
        return false;
    }
    let runners = cx.method_facts.runners.get_or_init(|| runners(cx));
    let own = cx.model.command_at(&command.node);
    runners
        .get(&command.scope)
        .is_some_and(|commands| commands.other_than(own))
}

/// The commands of each scope that may run a method that reaches into its
/// caller's frame, as [`runs_caller_code`] says.
fn runners(cx: &Ctx) -> HashMap<ScopeId, Few> {
    let mut runners: HashMap<ScopeId, Few> = HashMap::new();
    for (id, c) in cx.model.commands.iter().enumerate() {
        if c.placement.foreign {
            continue;
        }
        let of_scope = runners.entry(c.scope).or_default();
        if !of_scope.full() && may_run_reaching(cx, id, c) {
            of_scope.add(id);
        }
    }
    runners
}

/// Whether command `c`, number `id`, may run a method that reaches into its
/// caller's frame.
fn may_run_reaching(cx: &Ctx, id: usize, c: &Command) -> bool {
    let reaches = |view: Option<ClassView>| view.is_none_or(|v| v.reaches_callers);
    match (&c.target, c.name.as_deref()) {
        (Target::Dynamic, _) => reaches(
            cx.model
                .receiver_class(id)
                .and_then(|class| surely_made_by(cx, &class.namespace, &class.name)),
        ),
        (Target::Signature, Some("my")) => true,
        (Target::Unknown, Some(name)) => {
            let namespace = call_namespace(c, name);
            let word = c.shapes.get(1).and_then(|s| s.literal.as_deref());
            if let Some(class) = cx
                .context
                .class(namespace, name)
                .filter(|_| matches!(word, Some("new" | "create")))
            {
                return class.reaches_callers;
            }
            if let Some(key) = cx.context.object_class(namespace, name) {
                return reaches(cx.context.class("::", &format!("::{key}")));
            }
            cx.workspace_knows(c, name)
        }
        _ => false,
    }
}
