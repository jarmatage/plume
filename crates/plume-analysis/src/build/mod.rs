//! Building the [`FileModel`]: commands, targets, scopes, procs and classes.
//!
//! One walk over the tree visits every `SCRIPT` reachable through nested
//! scripts, command substitutions (anywhere in a word, expressions
//! included), `switch` arm bodies and lambda bodies. It runs on an explicit
//! work stack, so deep input can't overflow the call stack.
//!
//! The walk follows the bindings the parser classified the file with: the
//! registry's, except for calls that a user `proc` shadows (see
//! [`is_shadowed`]). So the scopes never depend on the file's procs, and
//! targets are resolved once every proc is known; calls before a
//! definition resolve too.

mod classes;
mod params;

pub(crate) use classes::class_key;
use classes::definition_class;
use params::{lambda_namespace, lambda_params, normalize_namespace, parse_params};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use plume_signatures::{ArgType, BindStatus, Binding, Registry, Role, ScriptContext, SigBody};
use plume_syntax::{
    Dialect, SyntaxKind, SyntaxNode, TextRange, TextSize, WalkEvent, WordShape, command_words,
    source_text, word_shape_of,
};

use crate::model::{
    ClassDef, Command, CommandId, FileModel, ObjectDef, ObjectMethods, Param, Placement, ProcDef,
    ProcId, ProcIndex, Scope, ScopeId, ScopeKind, Target, UnresolvedClass,
};
use crate::names::{namespace_of, qualify};
use crate::oo;
use crate::shadow::{Parsed, Shadow, is_shadowed, parse_source, script_dialect};
use crate::vars::add_events;

/// A parsed file with its model. The nodes of both are of one tree, so it
/// stays in the thread that made it.
#[derive(Debug)]
pub struct Analyzed {
    /// The file's tree.
    pub parsed: Parsed,
    /// What [`analyze`] makes of it.
    pub model: FileModel,
}

impl Analyzed {
    /// Parses and analyzes `text`.
    #[must_use]
    pub fn new(text: &str, registry: &Registry) -> Analyzed {
        Analyzed::of(parse_source(text, registry), text, registry)
    }

    /// Analyzes `parsed`, which `text` gives with `registry`.
    pub(crate) fn of(parsed: Parsed, text: &str, registry: &Registry) -> Analyzed {
        let model = analyze_text(&parsed, text, registry);
        Analyzed { parsed, model }
    }
}

/// Build the file model of a parsed file.
#[must_use]
pub fn analyze(parsed: &Parsed, registry: &Registry) -> FileModel {
    analyze_text(parsed, &source_text(&parsed.parse.syntax_node()), registry)
}

/// [`analyze`] of a file whose text, `text`, is at hand.
fn analyze_text(parsed: &Parsed, text: &str, registry: &Registry) -> FileModel {
    let root = parsed.parse.syntax_node();
    let mut b = Builder {
        registry,
        text,
        shadow: &parsed.shadowed,
        commands: Vec::new(),
        scopes: Vec::new(),
        procs: Vec::new(),
        classes: Vec::new(),
        objects: Vec::new(),
        objdefined: Vec::new(),
        dynamic_objdefine: false,
        object_methods: Vec::new(),
        class_ids: HashMap::new(),
        scope_owner: Vec::new(),
        parents: Vec::new(),
        structural: Vec::new(),
        never_run: Vec::new(),
        reconfigured: BTreeSet::new(),
        unresolved_definitions: Vec::new(),
        constructors: oo::Constructors::default(),
    };
    let ctx = Ctx {
        scope: 0,
        namespace: "::".to_owned(),
        dialect: Dialect::Tcl,
        chain: Vec::new(),
        conditional: false,
        class: None,
        parent: None,
        via_subst: false,
        run_chain: Vec::new(),
        placement: Placement::default(),
    };
    let mut stack = vec![Work::Script(Box::new(Script {
        node: root,
        ctx,
        opens: Opens::Scope {
            kind: ScopeKind::Global,
            params: None,
            namespace: "::".to_owned(),
        },
        owner: None,
    }))];
    while let Some(work) = stack.pop() {
        match work {
            Work::Script(script) => b.script(*script, &mut stack),
            Work::Command { node, ctx } => b.command(node, &ctx, &mut stack),
        }
    }
    b.resolve_targets();
    b.command_paths();
    b.computed_definitions();
    b.mark_unresolved_definitions();
    b.constructors.resolve(&mut b.classes);
    let mut model = FileModel {
        commands: b.commands,
        scopes: b.scopes,
        procs: b.procs,
        classes: b.classes,
        objects: b.objects,
        objdefined: b.objdefined,
        dynamic_objdefine: b.dynamic_objdefine,
        object_methods: b.object_methods,
        unresolved_variables: b
            .unresolved_definitions
            .iter()
            .filter(|u| u.variables)
            .map(|u| UnresolvedClass {
                relative: u.relative.clone(),
                key: u.key.clone(),
            })
            .collect(),
        receivers: HashMap::new(),
        events: Vec::new(),
        qualified_events: Vec::new(),
        possible_scripts: Vec::new(),
        possible_commands: Vec::new(),
        proc_reach: Vec::new(),
        tail_calls: Vec::new(),
        method_tail_calls: Vec::new(),
        word_bodies: Vec::new(),
        reaching_methods: BTreeMap::new(),
        reaching_constructors: BTreeMap::new(),
        set_in_callers: BTreeSet::new(),
        linked_from_callers: BTreeSet::new(),
        never_run: b.never_run,
        reconfigured: b.reconfigured,
    };
    model.never_run.sort_by_key(|dead| dead.start());
    add_events(&mut model, registry, b.shadow, &b.scope_owner, &b.parents);
    model.receivers = oo::receivers(&model);
    model
}

/// Where a command is, as its enclosing scripts say.
#[derive(Debug, Clone)]
struct Ctx {
    scope: ScopeId,
    namespace: String,
    dialect: Dialect,
    /// The enclosing commands in the same scope, outermost first.
    chain: Vec<CommandId>,
    conditional: bool,
    /// The class a `TclOO` definition script defines.
    class: Option<String>,
    /// The command whose word holds the script.
    parent: Option<CommandId>,
    /// The script is a command substitution in that command's word.
    via_subst: bool,
    /// The enclosing commands whose run includes this script's
    /// ([`Command::run_chain`]).
    run_chain: Vec<CommandId>,
    /// [`Command::placement`] of the script's commands.
    placement: Placement,
}

/// The scope a nested script runs in.
#[derive(Debug)]
enum Opens {
    /// The enclosing command's scope (`ctx` already says which).
    Same,
    /// A new scope.
    Scope {
        kind: ScopeKind,
        params: Option<Vec<Param>>,
        namespace: String,
    },
}

/// A script to walk.
#[derive(Debug)]
struct Script {
    node: SyntaxNode,
    ctx: Ctx,
    opens: Opens,
    /// The command whose word holds the script, when it opens a scope.
    owner: Option<CommandId>,
}

#[derive(Debug)]
enum Work {
    Script(Box<Script>),
    Command {
        node: SyntaxNode,
        /// Shared by the commands of a script.
        ctx: Rc<Ctx>,
    },
}

/// A script nested in a word of command `id`, and what it takes over from
/// where the command is.
struct Opener<'a> {
    script: SyntaxNode,
    /// The command's context.
    ctx: &'a Ctx,
    id: CommandId,
    /// The chain of a script that runs in the command's scope.
    chain: &'a [CommandId],
    run_chain: &'a [CommandId],
    /// Whether a script that is a word may not run.
    conditional: bool,
}

impl Opener<'_> {
    /// The script runs in the command's scope.
    fn same(&self, dialect: Dialect, class: Option<String>) -> Box<Script> {
        Box::new(Script {
            node: self.script.clone(),
            ctx: Ctx {
                scope: self.ctx.scope,
                namespace: self.ctx.namespace.clone(),
                dialect,
                chain: self.chain.to_vec(),
                conditional: self.conditional,
                class,
                parent: Some(self.id),
                via_subst: false,
                run_chain: self.run_chain.to_vec(),
                placement: self.ctx.placement,
            },
            opens: Opens::Same,
            owner: None,
        })
    }

    /// The script opens a scope of its own.
    fn open(&self, kind: ScopeKind, params: Option<Vec<Param>>, namespace: String) -> Box<Script> {
        Box::new(Script {
            node: self.script.clone(),
            ctx: Ctx {
                scope: self.ctx.scope,
                namespace: namespace.clone(),
                dialect: Dialect::Tcl,
                chain: Vec::new(),
                conditional: self.conditional,
                class: None,
                parent: Some(self.id),
                via_subst: false,
                run_chain: self.run_chain.to_vec(),
                placement: self.ctx.placement,
            },
            opens: Opens::Scope {
                kind,
                params,
                namespace,
            },
            owner: Some(self.id),
        })
    }

    /// A command substitution in `word` runs where its command does, every
    /// time unless an expression operator may skip it.
    fn substituted(&self, word: &SyntaxNode) -> Box<Script> {
        let in_expr = self
            .script
            .ancestors()
            .take_while(|a| a != word)
            .any(|a| a.kind() == SyntaxKind::EXPR);
        Box::new(Script {
            node: self.script.clone(),
            ctx: Ctx {
                scope: self.ctx.scope,
                namespace: self.ctx.namespace.clone(),
                dialect: Dialect::Tcl,
                chain: self.chain.to_vec(),
                conditional: self.ctx.conditional || in_expr,
                class: None,
                parent: Some(self.id),
                via_subst: true,
                run_chain: self.run_chain.to_vec(),
                placement: self.ctx.placement,
            },
            opens: Opens::Same,
            owner: None,
        })
    }
}

/// How a `Script(Global)` word runs.
enum GlobalScript {
    /// Now, in this interpreter: `uplevel #0 SCRIPT`, `interp eval {}
    /// SCRIPT`.
    Immediate,
    /// In another interpreter: `interp eval PATH SCRIPT` with any other
    /// path, a computed one included.
    Foreign,
    /// Later: a callback (`after`, `fileevent`, `chan event`, `package
    /// ifneeded`, `trace` …).
    Deferred,
}

/// How the `Script(Global)` word `i` of a command runs.
fn global_script(f: &Facts, i: usize) -> GlobalScript {
    match f.sig.as_deref() {
        // The handler gives a global script only after a literal `#0`.
        Some("uplevel") => GlobalScript::Immediate,
        // `interp eval PATH SCRIPT`: the path is the word before.
        Some("interp") => {
            let this = i
                .checked_sub(1)
                .and_then(|p| f.shapes.get(p))
                .is_some_and(|s| s.value() == Some(""));
            if this {
                GlobalScript::Immediate
            } else {
                GlobalScript::Foreign
            }
        }
        _ => GlobalScript::Deferred,
    }
}

struct Builder<'a> {
    registry: &'a Registry,
    /// The text of the file.
    text: &'a str,
    shadow: &'a Shadow,
    commands: Vec<Command>,
    scopes: Vec<Scope>,
    procs: Vec<ProcDef>,
    classes: Vec<ClassDef>,
    objects: Vec<ObjectDef>,
    objdefined: Vec<String>,
    dynamic_objdefine: bool,
    object_methods: Vec<ObjectMethods>,
    /// Each class's index in `classes`, by name.
    class_ids: HashMap<String, usize>,
    /// For each scope, the command whose word opened it.
    scope_owner: Vec<Option<CommandId>>,
    /// For each command, the command whose word holds its script, and
    /// whether that script is a command substitution.
    parents: Vec<(Option<CommandId>, bool)>,
    /// For each command, whether the walk followed a signature binding.
    structural: Vec<bool>,
    /// [`FileModel::never_run`].
    never_run: Vec<TextRange>,
    /// [`FileModel::reconfigured`].
    reconfigured: BTreeSet<String>,
    /// Definitions that may define a class plume can't resolve: `None` for
    /// any class, else the relative name written, and the class it was keyed
    /// as (which records the definitions itself); and whether they may
    /// declare variables (they always may add methods and superclasses).
    unresolved_definitions: Vec<Unresolved>,
    /// What gives each class its constructor.
    constructors: oo::Constructors,
}

/// A definition of a class plume can't resolve (see
/// [`Builder::unresolved_definitions`]).
struct Unresolved {
    relative: Option<String>,
    key: Option<String>,
    variables: bool,
}

/// What a command's binding says about it, for the scopes it opens.
struct Facts<'b> {
    /// The command.
    id: CommandId,
    ctx: &'b Ctx,
    words: &'b [SyntaxNode],
    shapes: &'b [WordShape],
    binding: &'b Binding,
    /// The name of the signature the command binds to.
    sig: Option<String>,
    /// The `proc` it defines.
    proc_id: Option<ProcId>,
    /// The `TclOO` definition command it runs, and whether through `self`.
    definition: Option<(String, bool)>,
}

impl Facts<'_> {
    fn role(&self, i: usize) -> Option<&Role> {
        self.binding.roles.get(i)
    }

    fn literal(&self, i: usize) -> Option<&str> {
        self.shapes.get(i).and_then(|s| s.literal.as_deref())
    }

    /// Whether the command is `namespace eval` running its script.
    fn is_namespace_eval(&self) -> bool {
        self.sig.as_deref() == Some("namespace")
            && self.role(1) == Some(&Role::Subcommand)
            && self
                .literal(1)
                .is_some_and(|w| !w.is_empty() && "eval".starts_with(w))
    }

    /// The class a method body this command defines belongs to.
    fn method_class(&self) -> Option<String> {
        let via_self = self.definition.as_ref().is_some_and(|(_, s)| *s);
        if via_self {
            return None;
        }
        match self.ctx.dialect {
            Dialect::Tcl if self.sig.as_deref() == Some("oo::define") => self
                .literal(1)
                .and_then(|name| class_key(&self.ctx.namespace, name)),
            Dialect::Tcl => None,
            Dialect::OoDefine | Dialect::OoObjDefine => self.ctx.class.clone(),
        }
    }
}

impl Builder<'_> {
    fn script(&mut self, script: Script, stack: &mut Vec<Work>) {
        let Script {
            node,
            mut ctx,
            opens,
            owner,
        } = script;
        if let Opens::Scope {
            kind,
            params,
            namespace,
        } = opens
        {
            let id = self.scopes.len();
            if let ScopeKind::Proc(p) = kind {
                self.procs[p].scope = Some(id);
            }
            self.scopes.push(Scope {
                kind,
                body: node.clone(),
                params,
                dynamic_writes: None,
                dynamic_reads: None,
                class_dependent: false,
                guarded: Vec::new(),
            });
            self.scope_owner.push(owner);
            ctx.scope = id;
            ctx.namespace = namespace;
            ctx.chain.clear();
        }
        let commands: Vec<SyntaxNode> = node
            .children()
            .filter(|n| n.kind() == SyntaxKind::COMMAND)
            .collect();
        let ctx = Rc::new(ctx);
        for command in commands.into_iter().rev() {
            stack.push(Work::Command {
                node: command,
                ctx: Rc::clone(&ctx),
            });
        }
    }

    /// A definition command plume can't bind may declare any variable, and
    /// define any method or superclass.
    fn unbound_definition(&mut self, ctx: &Ctx, binding: Option<&Binding>) {
        if binding.is_some_and(|b| b.status == BindStatus::Complete) {
            return;
        }
        match ctx.dialect {
            Dialect::OoDefine => {
                if let Some(class) = &ctx.class {
                    let entry = self.class_entry(class, false);
                    entry.dynamic.variables = true;
                    oo::unreadable(entry);
                }
            }
            Dialect::OoObjDefine => self.opaque_object(ctx.parent, None),
            Dialect::Tcl => {}
        }
    }

    fn command(&mut self, node: SyntaxNode, ctx: &Ctx, stack: &mut Vec<Work>) {
        let id = self.commands.len();
        let words = command_words(&node);
        let shapes: Vec<WordShape> = words
            .iter()
            .map(|word| word_shape_of(word, &self.text[word.text_range()]))
            .collect();
        let name = shapes.first().and_then(WordShape::value).map(str::to_owned);
        // The binding the parser classified the words with.
        let binding = match &name {
            Some(n) if is_shadowed(self.shadow, ctx.dialect, n) => None,
            Some(_) => self.registry.bind(ctx.dialect, &shapes),
            None => None,
        };
        if let Some(binding) = &binding {
            self.never_run.extend(
                words
                    .iter()
                    .zip(&binding.roles)
                    .filter_map(|(word, role)| never_run_text(word, role)),
            );
        }
        let sig = match (&name, &binding) {
            (Some(n), Some(_)) => self
                .registry
                .lookup(ctx.dialect, n)
                .map(|sig| sig.name.clone()),
            _ => None,
        };
        if sig.as_deref() == Some("namespace")
            && let Some(binding) = &binding
        {
            let path = self.registry.command_path(ctx.dialect, &shapes, binding);
            if path == ["namespace", "ensemble", "configure"]
                && let Some(ensemble) = reconfigures(&shapes)
            {
                self.reconfigured.insert(ensemble);
            }
        }
        self.parents.push((ctx.parent, ctx.via_subst));
        self.structural.push(binding.is_some());
        self.commands.push(Command {
            node,
            // The words, shapes and binding move in once they are read.
            words: Vec::new(),
            shapes: Vec::new(),
            dialect: ctx.dialect,
            name: name.clone(),
            // Resolved once every proc is known.
            target: if name.is_some() {
                Target::Unknown
            } else {
                Target::Dynamic
            },
            binding: None,
            // Filled once the bindings are settled.
            path: Vec::new(),
            scope: ctx.scope,
            namespace: ctx.namespace.clone(),
            chain: followed(&ctx.chain, id),
            run_chain: followed(&ctx.run_chain, id),
            conditional: ctx.conditional,
            placement: ctx.placement,
        });
        if ctx.dialect == Dialect::Tcl
            && let Some(object) = oo::object_of(&ctx.namespace, name.as_deref(), &shapes)
        {
            self.objects.push(object);
        }
        self.unbound_definition(ctx, binding.as_ref());
        let Some(binding) = binding else {
            // Command substitutions in the words still run here.
            self.push_nested(&words, &shapes, None, id, ctx, stack);
            let command = &mut self.commands[id];
            command.words = words;
            command.shapes = shapes;
            return;
        };
        let proc_id = self.proc_def(id, ctx, &words, &shapes, &binding, sig.as_deref());
        let definition = sig
            .as_deref()
            .and_then(|s| self.oo_definition(ctx.dialect, s, &shapes, &binding.roles));
        let facts = Facts {
            id,
            ctx,
            words: &words,
            shapes: &shapes,
            binding: &binding,
            sig,
            proc_id,
            definition,
        };
        self.classes_of(&facts);
        self.push_nested(&words, &shapes, Some(&facts), id, ctx, stack);
        let command = &mut self.commands[id];
        command.words = words;
        command.shapes = shapes;
        command.binding = Some(binding);
    }

    /// Record the `proc` a complete `proc` command in plain Tcl defines.
    fn proc_def(
        &mut self,
        id: CommandId,
        ctx: &Ctx,
        words: &[SyntaxNode],
        shapes: &[WordShape],
        binding: &Binding,
        sig: Option<&str>,
    ) -> Option<ProcId> {
        if ctx.dialect != Dialect::Tcl
            || sig != Some("proc")
            || binding.status != BindStatus::Complete
        {
            return None;
        }
        let name = shapes.get(1)?.literal.clone();
        let qualified = name.as_deref().and_then(|n| {
            if n.starts_with("::") {
                Some(n.to_owned())
            } else if ctx.namespace.is_empty() {
                None
            } else {
                Some(qualify(&ctx.namespace, n))
            }
        });
        let params = Self::param_list(words, shapes, binding);
        self.procs.push(ProcDef {
            name,
            qualified,
            command: id,
            params,
            scope: None,
        });
        Some(self.procs.len() - 1)
    }

    /// The params of the binding's `ParamList` word; `None` when it has none
    /// or it isn't a literal, valid parameter list.
    fn param_list(
        words: &[SyntaxNode],
        shapes: &[WordShape],
        binding: &Binding,
    ) -> Option<Vec<Param>> {
        let i = binding
            .roles
            .iter()
            .position(|r| matches!(r, Role::Arg(ArgType::ParamList)))?;
        parse_params(shapes[i].literal.as_deref()?, &words[i])
    }

    /// Push the nested scripts of a command's words onto the work stack, so
    /// they are walked in source order right after the command.
    fn push_nested(
        &mut self,
        words: &[SyntaxNode],
        shapes: &[WordShape],
        facts: Option<&Facts>,
        id: CommandId,
        ctx: &Ctx,
        stack: &mut Vec<Work>,
    ) {
        let own_chain = &self.commands[id].chain;
        let mut nested = Vec::new();
        for (i, (word, shape)) in words.iter().zip(shapes).enumerate() {
            if shape.has_no_parts() {
                continue;
            }
            let role = facts.and_then(|f| f.role(i));
            if role.is_some_and(|role| never_run_text(word, role).is_some()) {
                continue;
            }
            let mut walk = word.preorder();
            while let Some(event) = walk.next() {
                let WalkEvent::Enter(node) = event else {
                    continue;
                };
                if node.kind() != SyntaxKind::SCRIPT {
                    continue;
                }
                walk.skip_subtree();
                nested.push(self.nested_script(node, i, word, facts, id, ctx, own_chain));
            }
        }
        stack.extend(nested.into_iter().rev().map(Work::Script));
    }

    /// How a `SCRIPT` found in word `i` of a command runs.
    #[allow(clippy::too_many_arguments)]
    fn nested_script(
        &self,
        script: SyntaxNode,
        i: usize,
        word: &SyntaxNode,
        facts: Option<&Facts>,
        id: CommandId,
        ctx: &Ctx,
        own_chain: &[CommandId],
    ) -> Box<Script> {
        let parent = script.parent();
        let parent_kind = parent.as_ref().map(SyntaxNode::kind);
        let parent_is_word = parent.as_ref() == Some(word);
        let grandparent_kind = parent
            .as_ref()
            .and_then(SyntaxNode::parent)
            .map(|g| g.kind());
        let opener = Opener {
            script,
            ctx,
            id,
            chain: own_chain,
            run_chain: &self.commands[id].run_chain,
            conditional: ctx.conditional || !facts.is_some_and(Facts::is_namespace_eval),
        };
        if parent_kind == Some(SyntaxKind::CMD_SUBST) {
            return opener.substituted(word);
        }
        let ty = match facts.and_then(|f| f.role(i)) {
            Some(Role::Arg(ty) | Role::OptionValue(ty)) => Some(ty),
            _ => None,
        };
        match (ty, facts) {
            // A switch arm body.
            (Some(ArgType::SwitchArms), _)
                if parent_kind == Some(SyntaxKind::BRACED_WORD)
                    && grandparent_kind == Some(SyntaxKind::ARM_LIST) =>
            {
                opener.same(Dialect::Tcl, None)
            }
            // An `apply` lambda body.
            (Some(ArgType::Lambda), Some(f))
                if parent_kind == Some(SyntaxKind::BRACED_WORD)
                    && grandparent_kind == Some(SyntaxKind::LIST) =>
            {
                // `apply` runs its body right away, in a frame of its own.
                let params = lambda_params(word, f.literal(i));
                let namespace = lambda_namespace(f.literal(i));
                let mut body = opener.open(ScopeKind::Lambda, params, namespace);
                body.ctx.placement.in_proc = true;
                body
            }
            (Some(ty), Some(f)) if parent_is_word => self.script_word(&opener, f, i, ty),
            // A script the binding doesn't account for: it runs somewhere
            // plume can't see.
            _ => opener.open(ScopeKind::Opaque, None, String::new()),
        }
    }

    /// How the script that is the whole word `i`, bound as `ty`, runs.
    fn script_word(&self, opener: &Opener, f: &Facts, i: usize, ty: &ArgType) -> Box<Script> {
        match ty {
            ArgType::Script(ScriptContext::Same) => opener.same(Dialect::Tcl, None),
            ArgType::Script(ScriptContext::Global) => {
                let mut body = opener.same(Dialect::Tcl, None);
                let c = &mut body.ctx;
                "::".clone_into(&mut c.namespace);
                c.scope = 0;
                if opener.ctx.scope != 0 {
                    c.chain.clear();
                }
                match global_script(f, i) {
                    GlobalScript::Immediate => {}
                    GlobalScript::Foreign => c.placement.foreign = true,
                    GlobalScript::Deferred => {
                        c.placement.deferred = true;
                        c.run_chain.clear();
                    }
                }
                body
            }
            ArgType::Script(ScriptContext::Namespace) => {
                let namespace = match f.literal(2) {
                    Some(n) if n.starts_with("::") => normalize_namespace(n),
                    Some(n) if !opener.ctx.namespace.is_empty() => {
                        normalize_namespace(&qualify(&opener.ctx.namespace, n))
                    }
                    _ => String::new(),
                };
                opener.open(ScopeKind::Namespace(namespace.clone()), None, namespace)
            }
            ArgType::Script(ScriptContext::Caller) => {
                opener.open(ScopeKind::Opaque, None, String::new())
            }
            ArgType::Script(ScriptContext::Proc) => {
                // A body is defined here and runs later, when called.
                let mut body = self.proc_like(f, opener);
                let c = &mut body.ctx;
                c.placement.in_proc = true;
                c.run_chain.clear();
                body
            }
            ArgType::OoDefineScript | ArgType::OoObjDefineScript => {
                let class = match ty {
                    ArgType::OoDefineScript => definition_class(f, i),
                    _ => None,
                };
                opener.same(script_dialect(f.role(i)), class)
            }
            // The parser re-parses no other word as a script.
            _ => opener.open(ScopeKind::Opaque, None, String::new()),
        }
    }

    /// The scope a `Script(Proc)` body opens: a proc's, a method's, or (for
    /// any other command) a lambda's.
    fn proc_like(&self, f: &Facts, opener: &Opener) -> Box<Script> {
        let mut params = Self::param_list(f.words, f.shapes, f.binding);
        if let Some(p) = f.proc_id {
            let namespace = self.procs[p]
                .qualified
                .as_deref()
                .map(namespace_of)
                .unwrap_or_default();
            return opener.open(ScopeKind::Proc(p), params, namespace);
        }
        let is_method = f.ctx.dialect != Dialect::Tcl
            || matches!(f.sig.as_deref(), Some("oo::define" | "oo::objdefine"));
        if !is_method {
            return opener.open(ScopeKind::Lambda, params, String::new());
        }
        if params.is_none()
            && f.definition.as_ref().is_some_and(|(d, _)| {
                d == "oo::define::destructor" || d == "oo::objdefine::destructor"
            })
        {
            params = Some(Vec::new());
        }
        let definition = f.definition.as_ref();
        let constructor = definition.is_some_and(|(d, _)| d == "oo::define::constructor");
        opener.open(
            ScopeKind::Method {
                class: f.method_class(),
                constructor,
            },
            params,
            String::new(),
        )
    }

    /// Where the first definition of each proc starts, by qualified name,
    /// for the names that only top-level `proc`s define.
    fn defined_at_top_level(&self) -> HashMap<String, TextSize> {
        let mut first: HashMap<&str, Option<TextSize>> = HashMap::new();
        for proc in &self.procs {
            let Some(qualified) = proc.qualified.as_deref() else {
                continue;
            };
            let command = &self.commands[proc.command];
            let at = (!command.placement.in_proc).then(|| command.node.text_range().start());
            let entry = first.entry(qualified).or_insert(at);
            *entry = entry.zip(at).map(|(a, b)| a.min(b));
        }
        first
            .into_iter()
            .filter_map(|(name, at)| Some((name.to_owned(), at?)))
            .collect()
    }

    /// Set [`Command::path`] once no binding changes any more.
    fn command_paths(&mut self) {
        for command in &mut self.commands {
            if let Some(binding) = &command.binding {
                command.path =
                    self.registry
                        .command_path(command.dialect, &command.shapes, binding);
            }
        }
    }

    /// Resolve every command's target now that every proc is known.
    fn resolve_targets(&mut self) {
        let index = ProcIndex::new(&self.procs);
        let defined = self.defined_at_top_level();
        // Where each command ends, but for a `namespace`, whose script runs
        // once: any other command may run what it holds again.
        let ends: Vec<Option<TextSize>> = self
            .commands
            .iter()
            .map(|c| {
                let name = c.name.as_deref().map(|n| n.trim_start_matches("::"));
                (name != Some("namespace")).then(|| c.node.text_range().end())
            })
            .collect();
        for command in &mut self.commands {
            let Some(name) = &command.name else {
                continue;
            };
            let proc = (command.dialect == Dialect::Tcl)
                .then(|| index.resolve(&command.namespace, name))
                .flatten();
            // In `::tcl::dict`, `for` is `dict for`, which plume doesn't
            // bind: neither the global command nor a global proc runs.
            let own = |p: ProcId| {
                self.procs[p].qualified == Some(format!("{}::{name}", command.namespace))
            };
            if command.dialect == Dialect::Tcl
                && ensembles_own(self.registry, &command.namespace, name)
                && !proc.is_some_and(own)
            {
                command.target = Target::Unknown;
                command.binding = None;
                continue;
            }
            // At the top level, before the file's own `proc` of a bundled
            // name has run, the name is still the bundled command. A loop
            // that holds both runs the call again afterwards.
            let ran_by = command
                .run_chain
                .iter()
                .find_map(|&c| ends[c])
                .unwrap_or_else(|| command.node.text_range().end());
            let early = !command.placement.in_proc
                && !command.placement.deferred
                && !command.placement.foreign
                && proc.is_some_and(|p| {
                    self.procs[p]
                        .qualified
                        .as_deref()
                        .and_then(|q| defined.get(q))
                        .is_some_and(|&at| ran_by <= at)
                });
            // So is a linking command where a proc of its name elsewhere
            // made the parser read it as a value (`proc x::variable`).
            let beside = proc.is_none()
                && command.binding.is_none()
                && matches!(
                    name.trim_start_matches("::"),
                    "global" | "upvar" | "variable"
                );
            if (early || beside) && self.registry.get(name.trim_start_matches("::")).is_some() {
                // Its scripts weren't read, so such a call stays unknown.
                command.binding = self
                    .registry
                    .bind(command.dialect, &command.shapes)
                    .filter(|binding| !runs_scripts(binding));
                command.target = if command.binding.is_some() {
                    Target::Signature
                } else {
                    Target::Unknown
                };
                continue;
            }
            command.target = if let Some(p) = proc {
                Target::Proc(p)
            } else if command.binding.is_some() {
                Target::Signature
            } else {
                Target::Unknown
            };
            if command.target != Target::Signature {
                command.binding = None;
            }
        }
        // A call of a file's proc that the parser still read with a bundled
        // signature (a relative qualified name the shadow sets don't hold):
        // its script words are data passed to the proc, so the commands in
        // them call nothing plume knows, and the scopes opened inside it run
        // somewhere plume can't see. Its command substitutions still run.
        let n = self.commands.len();
        let mut misread = vec![false; n];
        let mut data = vec![false; n];
        for c in 0..n {
            misread[c] = self.commands[c].target != Target::Signature && self.structural[c];
            if let (Some(p), via_subst) = self.parents[c] {
                data[c] = data[p] || (misread[p] && !via_subst);
            }
            if data[c] {
                self.commands[c].target = Target::Unknown;
                self.commands[c].binding = None;
            }
        }
        for (scope, owner) in self.scope_owner.iter().enumerate() {
            if !owner.is_some_and(|o| misread[o] || data[o]) {
                continue;
            }
            if let ScopeKind::Proc(p) = self.scopes[scope].kind {
                self.procs[p].scope = None;
            }
            self.scopes[scope].kind = ScopeKind::Opaque;
            self.scopes[scope].params = None;
        }
    }
}

/// The chain of command `id`, whose enclosing commands are `chain`.
fn followed(chain: &[CommandId], id: CommandId) -> Vec<CommandId> {
    let mut own = Vec::with_capacity(chain.len() + 1);
    own.extend_from_slice(chain);
    own.push(id);
    own
}

/// The ensemble a `namespace ensemble configure NAME ...` may give other
/// subcommands: one that sets `-map`, `-subcommands` or `-unknown`, or an
/// option plume can't read. A lone option is a query. `None` for a name that
/// isn't literal.
pub(crate) fn reconfigures(shapes: &[WordShape]) -> Option<String> {
    let name = shapes.get(3)?.literal.as_deref()?;
    let sets = (4..shapes.len().saturating_sub(1)).step_by(2).any(|i| {
        let Some(option) = shapes[i].literal.as_deref() else {
            return true;
        };
        option.len() > 1
            && ["-map", "-subcommands", "-unknown"]
                .iter()
                .any(|full| full.starts_with(option))
    });
    let expanded = shapes.iter().skip(4).any(|s| s.expanded);
    (sets || expanded).then(|| name.trim_start_matches("::").to_owned())
}

/// Whether the relative name `name` in `namespace` is a command of the
/// bundled ensemble whose own namespace that is: `for` in `::tcl::dict`.
#[must_use]
pub fn ensembles_own(registry: &Registry, namespace: &str, name: &str) -> bool {
    namespace
        .strip_prefix("::tcl::")
        .and_then(|ensemble| registry.get(ensemble))
        .is_some_and(|sig| {
            matches!(&sig.body, SigBody::Subcommands(subs) if subs.iter().any(|s| s.name == name))
        })
}

/// What is between the braces of a word that never runs: `None` for a word
/// that runs, for one that isn't braced (its substitutions still happen) and
/// for one with no close-brace, whose error is its own.
pub(crate) fn never_run_text(word: &SyntaxNode, role: &Role) -> Option<TextRange> {
    if !role.never_runs() || word.kind() != SyntaxKind::BRACED_WORD {
        return None;
    }
    let last = word.last_token()?;
    if last.kind() != SyntaxKind::R_BRACE {
        return None;
    }
    let brace = TextSize::from(1);
    let range = word.text_range();
    Some(TextRange::new(range.start() + brace, range.end() - brace))
}

/// Whether a binding has a word that is a script the command runs.
fn runs_scripts(binding: &Binding) -> bool {
    binding.roles.iter().any(|r| {
        matches!(
            r,
            Role::Arg(ty) | Role::OptionValue(ty) if matches!(
                ty,
                ArgType::Script(_)
                    | ArgType::SwitchArms
                    | ArgType::Lambda
                    | ArgType::OoDefineScript
                    | ArgType::OoObjDefineScript
            )
        )
    })
}
