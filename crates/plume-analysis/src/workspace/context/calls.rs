//! The calls of a file that plume reads, and what code it can't read may define.

use super::loads::dynamic_loads;
use super::tables::Tables;
#[cfg(doc)]
use crate::summary::{FileSummary, Indirection};
use std::collections::HashMap;

use plume_syntax::TextRange;

use crate::commands::Stop;
use crate::model::{NameRef, UnresolvedClass};
use crate::names::tail;
use crate::workspace::graph::{FileId, Graph};
use crate::workspace::packages::Found;

/// Whether file `at` may run code plume can't read that may set global
/// variables: outside a proc body, any of the
/// [`dynamic_loads`] (a `source` that reached no file, a computed or
/// expanded command name, a script word the parser didn't read as one, a
/// `subst` that may run commands, ...); anywhere, a `package require` of a
/// package that is neither bundled nor found and readable (a computed
/// name, a known package such as Tk, a missing one or an opaque entry), or
/// a `load` or `auto_load`.
///
/// A method call that `typed` reads doesn't count.
/// A call outside proc bodies of a proc or method that may reach into the
/// frame it runs in counts.
pub(super) fn runs_unread_globally(graph: &Graph, at: FileId, typed: &TypedCalls) -> bool {
    let file = &graph.files[at];
    let summary = &file.summary;
    // Code plume can't read, outside proc bodies.
    let in_proc = |range: &TextRange| {
        summary.dynamic_loads_in_proc.contains(range)
            || summary
                .sources
                .iter()
                .any(|source| source.range == *range && source.place.in_proc)
    };
    let read = |range: &TextRange| typed.reads(graph, at, *range);
    let unread_code = dynamic_loads(graph, at)
        .iter()
        .any(|range| !in_proc(range) && !read(range));
    let unread_require = summary.requires.iter().enumerate().any(|(i, _)| {
        !matches!(
            file.found.get(i),
            Some(Some(Found::Bundled | Found::Files { opaque: false, .. }))
        )
    });
    let loads = summary
        .stops
        .iter()
        .any(|stop| matches!(stop.stop, Stop::Load | Stop::AutoLoad));
    let reaching = summary
        .top_calls
        .iter()
        .any(|call| typed.tables.reaching_call(call));
    unread_code || unread_require || loads || reaching
}

/// Whether file `at` has code plume can't read that may define methods,
/// for any class: anywhere in the file, since `oo::define`
/// works from any frame, a `source` that reached no file or another of
/// The [`dynamic_loads`] (`eval $s`, `uplevel #0 $s`, `{*}$cmd`,
/// `subst $s`, `load`, ...) other than a call through a computed command
/// name ([`FileSummary::computed_calls`]: `$o m`, as `unknown-command`
/// reads it, but not `$cmd R method m ...`), or a `package require` of a
/// package that is neither bundled, known (`Tk`), nor found and readable. A
/// `source` reported as `source-not-found`, and a require that isn't tried and
/// finds nothing, fail in Tcl and so run nothing; the require still counts when
/// `auto_path_unknown` (a visible file computes an `auto_path` entry, so it may
/// be found).
///
/// [`FileSummary::computed_calls`]: crate::FileSummary::computed_calls
pub(super) fn may_define_unread(graph: &Graph, at: FileId, auto_path_unknown: bool) -> bool {
    let file = &graph.files[at];
    let summary = &file.summary;
    let reported = |range: &TextRange| {
        summary.sources.iter().any(|source| {
            source.range == *range && file.missing_sources.iter().any(|m| m.range == source.word)
        })
    };
    let unread_code = summary.indirection.computed_definition
        || dynamic_loads(graph, at)
            .iter()
            .any(|range| !summary.computed_calls.contains(range) && !reported(range));
    let unread_require =
        summary
            .requires
            .iter()
            .enumerate()
            .any(|(i, require)| match file.found.get(i) {
                Some(Some(Found::Bundled | Found::Known | Found::Files { opaque: false, .. })) => {
                    false
                }
                Some(Some(Found::Missing | Found::Version(_))) => {
                    require.probe || auto_path_unknown
                }
                _ => true,
            });
    unread_code || unread_require
}

/// The `visible` files that define a global or namespace variable, by the
/// variable's tail.
pub(super) fn definers(graph: &Graph, visible: &[FileId]) -> HashMap<String, Vec<FileId>> {
    let mut definers: HashMap<String, Vec<FileId>> = HashMap::new();
    for &at in visible {
        for q in &graph.files[at].summary.globals.defined {
            let files = definers.entry(tail(q).to_owned()).or_default();
            // The files come one after another.
            if files.last() != Some(&at) {
                files.push(at);
            }
        }
    }
    definers
}

/// The `visible` files whose top level reads a global that nothing in them
/// defines, by the global's name.
pub(super) fn readers(graph: &Graph, visible: &[FileId]) -> HashMap<String, Vec<FileId>> {
    let mut readers: HashMap<String, Vec<FileId>> = HashMap::new();
    for &at in visible {
        for name in &graph.files[at].summary.globals.env_reads {
            readers.entry(name.clone()).or_default().push(at);
        }
    }
    readers
}

/// Which method calls through a typed receiver plume reads as the visible
/// method body they run, as it reads a call of a visible proc, in one context.
pub(super) struct TypedCalls<'a> {
    tables: &'a Tables,
    /// Whether any typed call may be read: no visible method reaches into
    /// its caller's frame, no visible class has a `forward` (whose target
    /// may), no visible file gives an object or a class object methods of
    /// its own with `oo::objdefine` or `self`, no visible file has code
    /// that may divert a call ([`Indirection::diverts_calls`]) or replace
    /// a command under a computed name or through `unknown`
    /// ([`Indirection::unknown_handler`]), and every typed call in a body
    /// is of a class complete here whose hierarchy doesn't reach into its
    /// caller.
    followable: bool,
    /// [`definers`].
    definers: &'a HashMap<String, Vec<FileId>>,
}

impl<'a> TypedCalls<'a> {
    pub(super) fn new(
        graph: &Graph,
        tables: &'a Tables,
        visible: &[FileId],
        definers: &'a HashMap<String, Vec<FileId>>,
    ) -> TypedCalls<'a> {
        let forwards = tables
            .classes
            .values()
            .flatten()
            .any(|class| class.methods.iter().any(|m| m.forward));
        let follows = |class: &NameRef| {
            tables
                .find_class(&class.namespace, &class.name)
                .is_some_and(|key| {
                    let view = tables.cached_view(&key);
                    view.complete && !view.reaches_callers
                })
        };
        let followable = tables.reaching_methods.is_empty()
            && tables.objdefined.is_empty()
            && !tables.unknowable.objects
            && !forwards
            && visible.iter().all(|&at| {
                let summary = &graph.files[at].summary;
                !summary.indirection.diverts_calls
                    && !summary.indirection.unknown_handler
                    && summary.body_receiver_calls.iter().all(follows)
            });
        TypedCalls {
            tables,
            followable,
            definers,
        }
    }

    /// Whether the command at `range` of file `at` is a method call through
    /// a typed receiver that no other visible file, link or unnamed frame
    /// may retype, of a class complete in the context whose
    /// hierarchy has no method that reaches into its caller's frame, in a
    /// file that runs at the global level.
    fn reads(&self, graph: &Graph, at: FileId, range: TextRange) -> bool {
        if !self.followable {
            return false;
        }
        let file = &graph.files[at];
        if graph.sourced_in_proc(&file.path) || graph.sourced_in_namespace(&file.path) {
            return false;
        }
        let globals = &file.summary.globals;
        let retyped = |receiver: &str| {
            self.definers
                .get(receiver)
                .is_some_and(|files| files.iter().any(|&f| f != at))
                || globals.linked.iter().any(|q| tail(q) == receiver)
                || globals
                    .defined
                    .iter()
                    .any(|q| q.starts_with("?::") && tail(q) == receiver)
        };
        file.summary
            .receiver_calls
            .iter()
            .any(|(r, class, receiver)| {
                *r == range
                    && !retyped(receiver)
                    && self
                        .tables
                        .find_class(&class.namespace, &class.name)
                        .is_some_and(|key| {
                            let view = self.tables.cached_view(&key);
                            view.complete && !view.reaches_callers
                        })
            })
    }
}

/// Whether definition `u` may declare variables for class `key`:
/// any class for a computed class word; else one the relative name
/// may find, other than the class it was recorded for.
pub(super) fn may_name(u: &UnresolvedClass, key: &str) -> bool {
    match &u.relative {
        None => true,
        Some(relative) => {
            u.key.as_deref() != Some(key)
                && (key == relative || key.ends_with(&format!("::{relative}")))
        }
    }
}
