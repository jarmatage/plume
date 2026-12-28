//! `TclOO` facts: the methods, constructors, superclasses and mixins a class's
//! definitions give it, the objects `X create NAME` makes, and the typed
//! receivers of `$o m` calls.
//!
//! The collection is called per command from `build/` (which knows the
//! class a definition belongs to); the receivers are computed from the
//! finished model, since they read its variable events.

use std::collections::HashMap;

use plume_syntax::{SyntaxElement, SyntaxKind, SyntaxNode, TextRange, WordShape};
use plume_syntax::{command_words, word_shape};

use crate::build::class_key;
use crate::model::{
    ClassDef, CommandId, Constructor, FileModel, MethodDef, NameRef, ObjectDef, Param, ScopeId,
    Target, VarEvent, VarEventKind, VarShape, value_at,
};
use crate::names::{is_identifier, string_match, var_name_parts};

/// One definition command of a class (`method`, `superclass`, ...), as a
/// complete binding read it.
pub(crate) struct Definition<'a> {
    /// The full name of the definition command (`oo::define::method`).
    pub name: &'a str,
    /// The words of the whole command.
    pub shapes: &'a [WordShape],
    /// The index of the word after the definition command's name.
    pub start: usize,
    /// The namespace the command is in.
    pub namespace: &'a str,
    /// The params of its parameter list word, when it has a valid literal one.
    pub params: Option<Vec<Param>>,
    pub range: TextRange,
    /// The words of the whole command.
    pub words: &'a [SyntaxNode],
    /// The comment block above the command.
    pub doc: Option<String>,
    /// Wherever the class is, the command surely ran on it.
    pub certain: bool,
}

/// Record what a definition command gives `class`. Definition commands that
/// change nothing plume tracks (`variable`, ...) are ignored, and so are
/// constructors, which [`Constructors`] collects.
pub(crate) fn record(class: &mut ClassDef, d: &Definition) {
    method_words(class, d);
    match d.name {
        "oo::define::method" | "oo::define::forward" => {
            let forward = d.name == "oo::define::forward";
            if let Some(name) = value_at(d.shapes, d.start) {
                // The definition of a method exports it again (tclsh
                // 8.6.17).
                class.unexports.retain(|unexport| unexport != name);
                class.methods.push(MethodDef {
                    name: name.to_owned(),
                    params: if forward { None } else { d.params.clone() },
                    forward,
                    range: d.range,
                    word: d.words.get(d.start).map_or(d.range, SyntaxNode::text_range),
                    doc: d.doc.clone(),
                });
            } else {
                class.dynamic.methods = true;
                class.unnamed_methods = true;
            }
        }
        "oo::define::superclass" => {
            slot(&mut class.superclasses, &mut class.dynamic.supers, d);
        }
        "oo::define::mixin" => slot(&mut class.mixins, &mut class.dynamic.supers, d),
        "oo::define::export" | "oo::define::unexport" => {
            let export = d.name == "oo::define::export";
            for i in d.start..d.shapes.len() {
                match value_at(d.shapes, i) {
                    Some(name) if export => class.exports.push(name.to_owned()),
                    Some(name) if d.certain => class.unexports.push(name.to_owned()),
                    // It may not run: the method may be callable.
                    Some(_) => {}
                    None => class.dynamic.methods = true,
                }
            }
        }
        // A filter may take any call, of any method with any arguments
        // (tclsh 8.6.14).
        "oo::define::deletemethod" | "oo::define::renamemethod" | "oo::define::filter" => {
            class.dynamic.methods = true;
        }
        _ => {}
    }
}

/// Records the words of definition `d` that name a method of the class
/// other than the one it defines.
fn method_words(class: &mut ClassDef, d: &Definition) {
    let words = match d.name {
        "oo::define::export"
        | "oo::define::unexport"
        | "oo::define::renamemethod"
        | "oo::define::deletemethod"
        | "oo::define::filter" => d.start..d.shapes.len(),
        // `forward NAME my METHOD ...` calls a method of the object.
        "oo::define::forward" if value_at(d.shapes, d.start + 1) == Some("my") => {
            d.start + 2..d.shapes.len().min(d.start + 3)
        }
        _ => return,
    };
    for i in words {
        let Some(word) = d.words.get(i) else { continue };
        match value_at(d.shapes, i) {
            // A leading `-append`, `-set`, ... is a slot operation.
            Some(name) if name.starts_with('-') && i == d.start => {}
            Some(name) => class
                .method_words
                .push((name.to_owned(), word.text_range())),
            None => class.unnamed_methods = true,
        }
    }
}

/// When a command runs, as far as the constructors of a class go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    /// In source order, when the file is sourced.
    Always,
    /// In source order, if at all: in an `if` body, say.
    Maybe,
    /// At any time, if at all: in a proc or method body, or a callback.
    Later,
}

/// What one command, an `oo::class create` or an `oo::define`, leaves a
/// class as its constructor.
#[derive(Debug)]
struct Leaves {
    command: CommandId,
    creates: bool,
    when: When,
    constructor: Constructor,
}

/// The commands of a file that create a class or define its constructor, by
/// class and in source order.
#[derive(Debug, Default)]
pub(crate) struct Constructors(HashMap<String, Vec<Leaves>>);

impl Constructors {
    /// `command` creates `class`, so far without a constructor.
    pub(crate) fn create(&mut self, class: &str, command: CommandId, when: When) {
        self.0.entry(class.to_owned()).or_default().push(Leaves {
            command,
            creates: true,
            when,
            constructor: Constructor::Absent,
        });
    }

    /// Whether `command` is the one command of the file that creates
    /// `class` so far.
    pub(crate) fn only_created_by(&self, class: &str, command: CommandId) -> bool {
        let mut creators = self.0.get(class).into_iter().flatten();
        let first = creators.find(|leaves| leaves.creates);
        first.is_some_and(|first| first.command == command)
            && !creators.any(|leaves| leaves.creates)
    }

    /// The constructor definition `d`, which `command` holds or is, on
    /// `class`.
    pub(crate) fn define(&mut self, class: &str, command: CommandId, when: When, d: &Definition) {
        let constructor = match &d.params {
            _ if value_at(d.shapes, d.start + 1) == Some("") => Constructor::Empty,
            Some(params) => Constructor::Params(params.clone()),
            None => Constructor::Unreadable,
        };
        let commands = self.0.entry(class.to_owned()).or_default();
        // The last definition of one command wins.
        let creates = commands
            .pop_if(|last| last.command == command)
            .is_some_and(|last| last.creates);
        commands.push(Leaves {
            command,
            creates,
            when,
            constructor,
        });
    }

    /// Gives each of `classes` the constructor its definitions leave it: the
    /// last one's, but unknown params when one that may run after it, or not
    /// at all, disagrees.
    pub(crate) fn resolve(mut self, classes: &mut [ClassDef]) {
        for class in classes {
            let Some(mut commands) = self.0.remove(&class.name) else {
                continue;
            };
            // What runs at any time may run last. The sort is stable.
            commands.sort_by_key(|leaves| leaves.when == When::Later);
            let mut left: Option<Leaves> = None;
            for mut next in commands {
                let settled = next.when == When::Always
                    || match &left {
                        Some(left) => left.constructor.agrees(&next.constructor),
                        // The class isn't there unless this makes it.
                        None => next.creates,
                    };
                if !settled {
                    next.constructor = Constructor::Unreadable;
                }
                left = Some(next);
            }
            if let Some(left) = left {
                class.constructor = left.constructor;
            }
        }
    }
}

/// The class names of a `superclass` or `mixin` definition. A leading slot
/// operation other than `-append` and `-set` (`-clear`, one a user defines)
/// or a word that isn't literal makes the list dynamic.
fn slot(refs: &mut Vec<NameRef>, dynamic: &mut bool, d: &Definition) {
    for i in d.start..d.shapes.len() {
        match d.shapes[i].value() {
            None => *dynamic = true,
            Some("-append" | "-set") if i == d.start => {}
            Some(op) if i == d.start && op.starts_with('-') => *dynamic = true,
            Some(name) => refs.push(NameRef {
                name: name.to_owned(),
                namespace: d.namespace.to_owned(),
            }),
        }
    }
}

/// Mark `class` as defined in ways plume can't read.
pub(crate) fn unreadable(class: &mut ClassDef) {
    class.dynamic.methods = true;
    class.dynamic.supers = true;
    class.unnamed_methods = true;
}

/// The object an `X create NAME ...` command makes, when `X` and `NAME` are
/// literal (`name` is `X`; `namespace` is where the command is) and `X`
/// isn't `oo::class` or `oo::object`.
pub(crate) fn object_of(
    namespace: &str,
    name: Option<&str>,
    shapes: &[WordShape],
) -> Option<ObjectDef> {
    let class = name?;
    if value_at(shapes, 1) != Some("create") {
        return None;
    }
    if matches!(class.trim_start_matches("::"), "oo::class" | "oo::object") {
        return None;
    }
    Some(ObjectDef {
        name: class_key(namespace, value_at(shapes, 2)?)?,
        class: NameRef {
            name: class.to_owned(),
            namespace: namespace.to_owned(),
        },
    })
}

/// The object word of an `oo::objdefine` command.
pub(crate) enum ObjdefineObject<'a> {
    /// The command has no object word.
    Absent,
    /// The object word isn't literal.
    Dynamic,
    /// The object's name as written.
    Literal(&'a str),
}

/// The object word of an `oo::objdefine` command.
pub(crate) fn objdefine_object(shapes: &[WordShape]) -> ObjdefineObject<'_> {
    let Some(shape) = shapes.get(1) else {
        return ObjdefineObject::Absent;
    };
    match shape.value() {
        Some(object) => ObjdefineObject::Literal(object),
        None => ObjdefineObject::Dynamic,
    }
}

/// What the writes of one variable say about its class.
struct Typed {
    /// The class every write so far agrees on.
    class: Option<NameRef>,
    /// No event rules the variable out.
    ok: bool,
}

/// The class of the object each command calls through a variable, by
/// [`FileModel::receiver_class`]'s rules.
pub(crate) fn receivers(model: &FileModel) -> HashMap<CommandId, NameRef> {
    let called: Vec<(CommandId, String)> = model
        .commands
        .iter()
        .enumerate()
        .filter_map(|(id, command)| {
            let name = receiver_variable(command.words.first(), command.shapes.first())?;
            // A class may declare the variable for its methods.
            let scope = &model.scopes[command.scope];
            (scope.dynamic_writes.is_none() && !scope.class_dependent).then_some((id, name))
        })
        .collect();
    if called.is_empty() {
        return HashMap::new();
    }
    let mut vars: HashMap<(ScopeId, &str), Typed> = HashMap::new();
    for e in &model.events {
        let var = vars.entry((e.scope, e.name.as_str())).or_insert(Typed {
            class: None,
            ok: true,
        });
        match e.kind {
            VarEventKind::Read | VarEventKind::Mention => {}
            VarEventKind::Write { assignment: true } => match typed_write(model, e) {
                Some(class) if var.class.is_none() => var.class = Some(class),
                Some(class) => var.ok &= var.class.as_ref() == Some(&class),
                None => var.ok = false,
            },
            _ => var.ok = false,
        }
    }
    let mut out = HashMap::new();
    for (id, name) in called {
        if let Some(Typed {
            class: Some(class),
            ok: true,
        }) = vars.get(&(model.commands[id].scope, name.as_str()))
        {
            out.insert(id, class.clone());
        }
    }
    out
}

/// The variable a word is exactly `$name` of, with no index.
pub(crate) fn receiver_variable(
    word: Option<&SyntaxNode>,
    shape: Option<&WordShape>,
) -> Option<String> {
    let word = word.filter(|w| w.kind() == SyntaxKind::BARE_WORD)?;
    // A word with a literal has no substitution.
    if shape.is_none_or(|s| s.expanded || s.literal.is_some()) {
        return None;
    }
    let mut parts = word.children_with_tokens();
    let (Some(SyntaxElement::Node(subst)), None) = (parts.next(), parts.next()) else {
        return None;
    };
    if subst.kind() != SyntaxKind::VAR_SUBST
        || subst
            .children()
            .any(|n| n.kind() == SyntaxKind::ARRAY_INDEX)
    {
        return None;
    }
    let name = subst
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    match var_name_parts(name.text()) {
        Some((base, false)) if is_identifier(&base) => Some(base),
        _ => None,
    }
}

/// The class of `set v [X new ...]` or `set v [X create N ...]`, when event
/// `e` is the write of that command.
fn typed_write(model: &FileModel, e: &VarEvent) -> Option<NameRef> {
    let command = model.commands.get(e.command)?;
    let is_set = command.target == Target::Signature
        && command.name.as_deref().map(|n| n.trim_start_matches("::")) == Some("set");
    if !is_set || e.shape != VarShape::Scalar || command.words.len() != 3 {
        return None;
    }
    if value_at(&command.shapes, 1) != Some(e.name.as_str()) {
        return None;
    }
    let inner = lone_command(&command.words[2])?;
    let words = command_words(&inner);
    let shapes: Vec<WordShape> = words.iter().map(word_shape).collect();
    let class = value_at(&shapes, 0).filter(|c| !c.is_empty())?;
    match value_at(&shapes, 1)? {
        "new" => {}
        "create" if shapes.get(2).is_some_and(|s| !s.expanded) => {}
        _ => return None,
    }
    Some(NameRef {
        name: class.to_owned(),
        namespace: command.namespace.clone(),
    })
}

/// The one command of a word that is exactly one complete `[...]`.
fn lone_command(word: &SyntaxNode) -> Option<SyntaxNode> {
    if word.kind() != SyntaxKind::BARE_WORD {
        return None;
    }
    let mut parts = word.children_with_tokens();
    let (Some(SyntaxElement::Node(subst)), None) = (parts.next(), parts.next()) else {
        return None;
    };
    if subst.kind() != SyntaxKind::CMD_SUBST
        || !subst
            .children_with_tokens()
            .any(|t| t.kind() == SyntaxKind::R_BRACKET)
    {
        return None;
    }
    let script = subst.children().find(|n| n.kind() == SyntaxKind::SCRIPT)?;
    let mut nodes = script.children();
    let command = nodes.next().filter(|n| n.kind() == SyntaxKind::COMMAND)?;
    nodes.next().is_none().then_some(command)
}

/// The definition commands `oo::define CLASS` takes as its next word.
const DEFINITIONS: [&str; 13] = [
    "constructor",
    "deletemethod",
    "destructor",
    "export",
    "filter",
    "forward",
    "method",
    "mixin",
    "renamemethod",
    "self",
    "superclass",
    "unexport",
    "variable",
];

/// Whether a call with these words may be an `oo::define` under a name plume
/// can't read: `$cmd R variable x` or `$cmd R {variable x}`. A plain
/// `$o m a` isn't.
pub(crate) fn may_define_class(shapes: &[WordShape]) -> bool {
    let [command, _, definition, ..] = shapes else {
        return false;
    };
    // The first word is the command, or that of a definition script.
    let first = |d: &str| d.split_whitespace().next().map(str::to_owned);
    let script = shapes.len() == 3;
    !command.expanded
        && command.literal.is_none()
        && definition.value().is_some_and(|d| {
            DEFINITIONS.contains(&d)
                || (script && first(d).is_some_and(|d| DEFINITIONS.contains(&d.as_str())))
        })
}

/// Whether the command at `path` with these words gives `oo::define` another
/// name, under which plume doesn't know its calls: an `interp alias`, a
/// `rename` or a `namespace import`.
pub(crate) fn gives_define_a_name(path: &[&str], shapes: &[WordShape]) -> bool {
    let is_define = |name: &str| name.trim_start_matches("::") == "oo::define";
    match path {
        ["interp", "alias"] => value_at(shapes, 5).is_some_and(is_define),
        ["rename"] => value_at(shapes, 1).is_some_and(is_define),
        ["namespace", "import"] => shapes
            .iter()
            .skip(2)
            .filter_map(WordShape::value)
            .any(|pattern| string_match(pattern.trim_start_matches("::"), "oo::define")),
        _ => false,
    }
}
