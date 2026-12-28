//! Each scope's events grouped by variable name, and which names a scope
//! defines.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::rc::Rc;

use plume_analysis::{FileModel, ScopeId, ScopeKind, VarEvent, VarEventKind};

use super::Ctx;

/// The variables of one scope.
pub(crate) struct ScopeNames<'a> {
    pub(crate) scope: ScopeId,
    pub(crate) names: BTreeMap<&'a str, Variable<'a>>,
}

/// What happens to one name in a scope.
#[derive(Default)]
pub(crate) struct Variable<'a> {
    /// In source order.
    pub(crate) events: Vec<&'a VarEvent>,
    pub(crate) set_by: SetBy<'a>,
}

/// What gives a variable a value or a binding in its scope.
#[derive(Clone, Copy, Default)]
pub(crate) enum SetBy<'a> {
    #[default]
    Nothing,
    /// Only commands that plume can't see into; the first of them.
    Maybe(&'a VarEvent),
    /// A write, a link or a parameter.
    Something,
}

impl<'a> ScopeNames<'a> {
    /// The events of `name` (none when the scope has none).
    pub(crate) fn events(&self, name: &str) -> &[&'a VarEvent] {
        self.names.get(name).map_or(&[], |v| v.events.as_slice())
    }

    pub(super) fn set_by(&self, name: &str) -> SetBy<'a> {
        self.names.get(name).map_or(SetBy::Nothing, |v| v.set_by)
    }
}

/// The events of every scope of `model`, by name; one entry per scope, in
/// scope order.
fn scope_names(model: &FileModel) -> Rc<[ScopeNames<'_>]> {
    let mut scopes: Vec<ScopeNames> = (0..model.scopes.len())
        .map(|scope| ScopeNames {
            scope,
            names: BTreeMap::new(),
        })
        .collect();
    for event in &model.events {
        let Some(s) = scopes.get_mut(event.scope) else {
            continue;
        };
        let variable = s.names.entry(event.name.as_str()).or_default();
        variable.events.push(event);
        variable.set_by = match (event.kind, variable.set_by) {
            (VarEventKind::Write { .. } | VarEventKind::Link | VarEventKind::Param, _) => {
                SetBy::Something
            }
            (VarEventKind::PossibleWrite, SetBy::Nothing) => SetBy::Maybe(event),
            (_, set_by) => set_by,
        };
    }
    scopes.into()
}

/// The variables a scope may have though nothing in it defines them: those its
/// class declares for its method bodies, and those a method that a computed
/// call may run (`$o $m`, `{*}$call`) sets there.
pub(crate) enum Declared<'a> {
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
    /// Whether `name` is known to be declared.
    pub(crate) fn declares(&self, name: &str) -> bool {
        matches!(self, Declared::Variables(names) if names.iter().any(|n| n == name))
    }

    /// Whether `name` is declared (always, when the declarations are
    /// unknown).
    pub(crate) fn may_declare(&self, name: &str) -> bool {
        matches!(self, Declared::Unknown) || self.declares(name)
    }
}

impl<'a> Ctx<'a> {
    /// The events of every scope, by name; one entry per scope, in scope
    /// order.
    pub(crate) fn scopes(&self) -> Rc<[ScopeNames<'a>]> {
        Rc::clone(self.scopes.get_or_init(|| scope_names(self.model)))
    }

    /// What the class of scope `s` declares. In a workspace that knows the
    /// class, its declarations in every visible file, which for a class of
    /// this file only adds names; else the file's own, unless code plume
    /// can't read may declare more. To them come the names a computed method
    /// call may set ([`Ctx::set_by_computed_calls`]).
    pub(crate) fn declared(&self, s: ScopeId) -> Rc<Declared<'a>> {
        if let Some(known) = self.declared.borrow().get(&s) {
            return Rc::clone(known);
        }
        let of_class = self.declared_by_class(s);
        let set = self.set_by_computed_calls(s);
        let declared = Rc::new(match of_class {
            _ if set.is_empty() => of_class,
            Declared::Nothing => Declared::Variables(Cow::Owned(set)),
            Declared::Variables(names) => {
                Declared::Variables(Cow::Owned([names.into_owned(), set].concat()))
            }
            Declared::Unknown => Declared::Unknown,
        });
        self.declared.borrow_mut().insert(s, Rc::clone(&declared));
        declared
    }

    /// [`Ctx::declared`] by the class of scope `s`.
    fn declared_by_class(&self, s: ScopeId) -> Declared<'a> {
        let ScopeKind::Method { class, .. } = &self.model.scopes[s].kind else {
            return Declared::Nothing;
        };
        let Some(class) = class else {
            return Declared::Unknown;
        };
        if let Some(view) = self.context.class("::", &format!("::{class}")) {
            // A declaration plume can't read in another file keeps even a
            // class of this file abstaining.
            return match view.variables {
                Some(variables) => Declared::Variables(Cow::Owned(variables)),
                None => Declared::Unknown,
            };
        }
        // The last one of the name.
        let mut classes = self.model.classes.iter().rev();
        match classes.find(|c| c.name == *class) {
            Some(c) if c.created && !c.dynamic.variables && !self.runs_unread_code() => {
                Declared::Variables(Cow::Borrowed(&c.variables))
            }
            _ => Declared::Unknown,
        }
    }
}
