//! What a variable name written in a command's scope names: a parameter, a
//! link, a variable its class declares, a local, or a global or namespace
//! variable. Navigation reads it for a word, and the summary for the places
//! a global is set.

use std::collections::HashMap;

use plume_signatures::{Level, level};
use plume_syntax::{SyntaxKind, SyntaxNode, TextRange, WordShape};

use crate::model::{
    FileModel, Param, ScopeId, ScopeKind, Target, VarEvent, VarEventKind, value_at,
};
use crate::names::qualify;
use crate::navigate::changes_scope;

/// What a name written in a scope names.
pub(crate) enum Bound<'m> {
    /// A parameter of the proc, method or lambda.
    Param(&'m Param),
    /// The first link of the name in the scope.
    Link(&'m VarEvent, Link),
    /// A variable the method's own class declares.
    Class(String),
    /// A local of the proc, method or lambda.
    Local,
    /// A global or namespace variable: the qualified names it may be, the
    /// one Tcl looks up first first.
    Global(Vec<String>),
    /// A name plume can't place.
    Nothing,
}

/// A link a `global`, `variable`, `upvar` or `namespace upvar` makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    /// The command: `global`, `variable`, `upvar`, `namespace upvar` or
    /// `my variable`.
    pub by: &'static str,
    /// The qualified name it links to; `None` when plume can't know it.
    pub target: Option<String>,
}

/// The base of a variable name: `a(x)` is `a`; `None` for an empty one.
pub(crate) fn base(name: &str) -> Option<&str> {
    let base = match name.find('(') {
        Some(open) if name.ends_with(')') => &name[..open],
        _ => name,
    };
    (!base.is_empty()).then_some(base)
}

/// Where a name goes in each scope of a file.
pub(crate) struct Binder<'m> {
    model: &'m FileModel,
    /// The first link of each name by scope.
    links: HashMap<(ScopeId, String), (&'m VarEvent, Link)>,
}

impl<'m> Binder<'m> {
    pub(crate) fn new(model: &'m FileModel) -> Binder<'m> {
        let mut links = HashMap::new();
        for e in &model.events {
            if e.kind != VarEventKind::Link {
                continue;
            }
            if let Some(link) = link_of(model, e) {
                links.entry((e.scope, e.name.clone())).or_insert((e, link));
            }
        }
        Binder { model, links }
    }

    /// [`Binder::new`] with the links that the commands of possible scripts
    /// make too: `global g` in the body of a `foreach_in_collection` links in
    /// the frame the body runs in. For navigation, which names what is
    /// written; a rule must not count on a script that may never run.
    /// Those in `elsewhere`, which run in another frame, link nothing.
    pub(crate) fn with_possible(model: &'m FileModel, elsewhere: &[TextRange]) -> Binder<'m> {
        let mut binder = Binder::new(model);
        if model.possible_commands.is_empty() {
            return binder;
        }
        let mut guesses: HashMap<TextRange, &VarEvent> = HashMap::new();
        for e in &model.events {
            if e.guessed && e.kind == VarEventKind::PossibleWrite {
                guesses.insert(e.range, e);
            }
        }
        for c in &model.possible_commands {
            let (Some(holder), Some(parsed)) = (
                model.commands.get(c.holder),
                c.words.first().and_then(SyntaxNode::parent),
            ) else {
                continue;
            };
            if c.path.is_empty()
                || changes_scope(&parsed)
                || elsewhere.iter().any(|r| r.contains_range(c.range))
            {
                continue;
            }
            let in_method = matches!(
                model.scopes.get(holder.scope).map(|s| &s.kind),
                Some(ScopeKind::Method { .. })
            );
            let path: Vec<&str> = c.path.iter().map(String::as_str).collect();
            let command = Linking {
                name: path.first().copied().unwrap_or_default(),
                shapes: &c.shapes,
                namespace: &holder.namespace,
                in_method,
            };
            for (i, word) in c.words.iter().enumerate() {
                let range = word.text_range() - parsed.text_range().start() + c.range.start();
                if let Some(e) = guesses.get(&range)
                    && let Some(link) = command.link(Some(i))
                {
                    binder
                        .links
                        .entry((e.scope, e.name.clone()))
                        .or_insert((e, link));
                }
            }
        }
        binder
    }

    /// What `name`, written in scope `scope_id` of `namespace`, names. `declares` tells
    /// whether a class declares a variable for its methods.
    pub(crate) fn bind(
        &self,
        scope_id: ScopeId,
        namespace: &str,
        name: &str,
        declares: &dyn Fn(&str, &str) -> bool,
    ) -> Bound<'m> {
        let scope = &self.model.scopes[scope_id];
        if matches!(scope.kind, ScopeKind::Opaque) {
            return Bound::Nothing;
        }
        // A qualified name is a namespace variable wherever it is written.
        if name.contains("::") {
            return match globals(namespace, name) {
                Some(names) => Bound::Global(names),
                None => Bound::Nothing,
            };
        }
        match &scope.kind {
            ScopeKind::Global | ScopeKind::Namespace(_) => match globals(namespace, name) {
                Some(names) => Bound::Global(names),
                None => Bound::Nothing,
            },
            ScopeKind::Opaque => Bound::Nothing,
            ScopeKind::Proc(_) | ScopeKind::Method { .. } | ScopeKind::Lambda => {
                if let Some(p) = scope.params.iter().flatten().find(|p| p.name == name) {
                    return Bound::Param(p);
                }
                if let Some((event, link)) = self.links.get(&(scope_id, name.to_owned())) {
                    return Bound::Link(event, link.clone());
                }
                if let ScopeKind::Method {
                    class: Some(class), ..
                } = &scope.kind
                    && declares(class, name)
                {
                    return Bound::Class(class.clone());
                }
                Bound::Local
            }
        }
    }

    /// The variable the write `e` of a proc's local sets, when the local is
    /// linked to a global or namespace variable plume can name.
    pub(crate) fn linked_target(&self, e: &VarEvent) -> Option<&Link> {
        self.links
            .get(&(e.scope, e.name.clone()))
            .map(|(_, link)| link)
    }
}

/// The qualified names a variable `name` written in `namespace` may be, in
/// the order Tcl looks them up. A relative name, one with `::` in it too,
/// tries the namespace's, then the global one. `None` for a relative name
/// in a namespace plume can't name.
fn globals(namespace: &str, name: &str) -> Option<Vec<String>> {
    if name.starts_with("::") {
        return Some(vec![name.to_owned()]);
    }
    match namespace {
        "" => None,
        "::" => Some(vec![qualify("::", name)]),
        ns => Some(vec![qualify(ns, name), qualify("::", name)]),
    }
}

/// The link event `e` makes, when its command links.
pub(crate) fn link_of(model: &FileModel, e: &VarEvent) -> Option<Link> {
    let c = model.commands.get(e.command)?;
    if c.target != Target::Signature {
        return None;
    }
    let name = c.name.as_deref()?;
    let name = name.strip_prefix("::").unwrap_or(name);
    let command = Linking {
        name,
        shapes: &c.shapes,
        namespace: &c.namespace,
        in_method: matches!(
            model.scopes.get(c.scope).map(|s| &s.kind),
            Some(ScopeKind::Method { .. })
        ),
    };
    command.link(c.words.iter().position(|w| w.text_range() == e.range))
}

/// A command that may link a name.
struct Linking<'a> {
    name: &'a str,
    shapes: &'a [WordShape],
    namespace: &'a str,
    in_method: bool,
}

impl Linking<'_> {
    /// The link the command makes of its word `i`.
    fn link(&self, i: Option<usize>) -> Option<Link> {
        let Linking {
            name,
            shapes,
            namespace,
            in_method,
        } = *self;
        let word = |at: Option<usize>| at.and_then(|i| value_at(shapes, i)).and_then(base);
        let (by, target) = match name {
            "global" => ("global", word(i).map(|n| qualify("::", n))),
            "variable" => {
                let target = match word(i) {
                    _ if in_method => None,
                    Some(n) if n.starts_with("::") => Some(n.to_owned()),
                    Some(n) if !namespace.is_empty() => Some(qualify(namespace, n)),
                    _ => None,
                };
                ("variable", target)
            }
            "upvar" => {
                // `upvar ?level? other local ...`: a level is there when the
                // arguments are odd in number.
                let leveled = shapes.len() % 2 == 0;
                let global = value_at(shapes, 1).and_then(level) == Some(Level::Absolute(0));
                let target = if leveled && global {
                    word(i.and_then(|i| i.checked_sub(1))).map(|n| qualify("::", n))
                } else {
                    None
                };
                ("upvar", target)
            }
            "namespace" if value_at(shapes, 1) == Some("upvar") => {
                let ns = value_at(shapes, 2).and_then(|ns| {
                    if ns.starts_with("::") {
                        Some(ns.to_owned())
                    } else if namespace.is_empty() {
                        None
                    } else {
                        Some(qualify(namespace, ns))
                    }
                });
                let other = word(i.and_then(|i| i.checked_sub(1)));
                let target = ns.zip(other).map(|(ns, other)| qualify(&ns, other));
                ("namespace upvar", target)
            }
            "my" if value_at(shapes, 1) == Some("variable") => ("my variable", None),
            _ => return None,
        };
        Some(Link { by, target })
    }
}

/// Whether `node` is a `VAR_SUBST` and the text of its name.
pub(crate) fn subst_name(node: &SyntaxNode) -> Option<String> {
    if node.kind() != SyntaxKind::VAR_SUBST {
        return None;
    }
    let token = node
        .children_with_tokens()
        .filter_map(plume_syntax::SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    // `${` with no closing brace reads as a name of the rest of the line.
    base(token.text())
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
}
