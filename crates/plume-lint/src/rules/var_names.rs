//! What the variable rules share: each scope's events grouped by variable
//! name, and which names a scope defines.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use plume_analysis::{ClassDef, FileModel, ScopeId, ScopeKind, VarEvent, VarEventKind};

use crate::context::Ctx;

/// The events of one scope, by variable name.
pub(super) struct ScopeNames<'a> {
    pub scope: ScopeId,
    /// Each name's events, in source order.
    pub names: BTreeMap<&'a str, Vec<&'a VarEvent>>,
}

impl<'a> ScopeNames<'a> {
    /// The events of `name` (none when the scope has none).
    pub fn events(&self, name: &str) -> &[&'a VarEvent] {
        self.names.get(name).map_or(&[], Vec::as_slice)
    }
}

/// The events of every scope of `model`, by name; one entry per scope, in
/// scope order.
pub(super) fn scope_names(model: &FileModel) -> Vec<ScopeNames<'_>> {
    let mut scopes: Vec<ScopeNames> = (0..model.scopes.len())
        .map(|scope| ScopeNames {
            scope,
            names: BTreeMap::new(),
        })
        .collect();
    for event in &model.events {
        if let Some(s) = scopes.get_mut(event.scope) {
            s.names.entry(event.name.as_str()).or_default().push(event);
        }
    }
    scopes
}

/// The variables a scope may have though nothing in it defines them: those its
/// class declares for its method bodies, and those a method that a computed
/// call may run (`$o $m`, `{*}$call`) sets there.
pub(super) enum Declared<'a> {
    /// Nothing is declared for the scope.
    Nothing,
    /// A scope with such a call, or a method of a class this file creates, or
    /// that the workspace shows whole, with every declaration seen.
    Variables(Cow<'a, [String]>),
    /// A method whose class may declare variables plume can't see: one no
    /// visible file creates, or with a declaration that isn't literal.
    Unknown,
}

impl Declared<'_> {
    /// Whether `name` is declared (always, when the declarations are
    /// unknown).
    pub fn may_declare(&self, name: &str) -> bool {
        match self {
            Declared::Nothing => false,
            Declared::Variables(names) => names.iter().any(|n| n == name),
            Declared::Unknown => true,
        }
    }
}

/// The classes of `model`, by name, for [`declared`].
pub(super) fn classes_by_name(model: &FileModel) -> HashMap<&str, &ClassDef> {
    model.classes.iter().map(|c| (c.name.as_str(), c)).collect()
}

/// What the class of scope `s` declares; `classes` is
/// [`classes_by_name`]'s. In a workspace that knows the class, its
/// declarations in every visible file ([`Ctx::class_variables`]),
/// which for a class of this file only adds names; else the file's
/// own, unless code plume can't read may declare more. To them come the
/// names a computed method call may set ([`Ctx::set_by_computed_calls`]).
pub(super) fn declared<'a>(
    cx: &Ctx<'a>,
    classes: &HashMap<&str, &'a ClassDef>,
    s: ScopeId,
) -> Declared<'a> {
    let of_class = declared_by_class(cx, classes, s);
    let set = cx.set_by_computed_calls(s);
    match of_class {
        _ if set.is_empty() => of_class,
        Declared::Nothing => Declared::Variables(Cow::Owned(set)),
        Declared::Variables(names) => {
            Declared::Variables(Cow::Owned([names.into_owned(), set].concat()))
        }
        Declared::Unknown => Declared::Unknown,
    }
}

/// [`declared`] by the class of scope `s`.
fn declared_by_class<'a>(
    cx: &Ctx<'a>,
    classes: &HashMap<&str, &'a ClassDef>,
    s: ScopeId,
) -> Declared<'a> {
    let Some(scope) = cx.model.scopes.get(s) else {
        return Declared::Nothing;
    };
    let ScopeKind::Method { class, .. } = &scope.kind else {
        return Declared::Nothing;
    };
    let Some(class) = class else {
        return Declared::Unknown;
    };
    if let Some(view) = cx.context.class("::", &format!("::{class}")) {
        // A declaration plume can't read in another file keeps even a
        // class of this file abstaining.
        return match view.variables {
            Some(variables) => Declared::Variables(Cow::Owned(variables)),
            None => Declared::Unknown,
        };
    }
    match classes.get(class.as_str()) {
        Some(c) if c.created && !c.dynamic.variables && !cx.runs_unread_code() => {
            Declared::Variables(Cow::Borrowed(&c.variables))
        }
        _ => Declared::Unknown,
    }
}

/// Whether an event gives its variable a value or a binding: a write, a
/// link, a parameter, or a possible write.
pub(super) fn defines(event: &VarEvent) -> bool {
    matches!(
        event.kind,
        VarEventKind::Write { .. }
            | VarEventKind::Link
            | VarEventKind::Param
            | VarEventKind::PossibleWrite
    )
}

/// Whether `name` has a definer in the scope: an event that [`defines`] it,
/// or its class's declaration in a method body.
pub(super) fn has_definer(names: &ScopeNames, declared: &Declared, name: &str) -> bool {
    declared.may_declare(name) || names.events(name).iter().any(|e| defines(e))
}
