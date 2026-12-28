//! Single-file and workspace analysis for plume.
//!
//! [`parse_source`] parses a file so that user `proc`s named like bundled
//! commands stop calls of that name from binding to the bundled signature.
//! [`analyze`] builds its [`FileModel`]: every command with its target and
//! binding, the scopes, the procs, the `TclOO` classes, and the variable
//! events of each scope.
//!
//! A [`Workspace`] summarizes every file of a project through a
//! [`WorkspaceHost`], follows their `source`, `package ifneeded` and
//! `package require` edges (the package path and the interpreter's
//! `auto_path` included), and gives each file a [`FileContext`]: the procs,
//! classes, globals and packages of the files it sees, and what it can't
//! know, for the cross-file rules.
//!
//! The stages in between (the summary of what other files can see of a
//! file, the package index) are reached through [`testing`], by tests only.
//!
//! ```
//! use plume_analysis::{analyze, parse_source};
//!
//! let registry = plume_signatures::Registry::bundled();
//! let parsed = parse_source("proc greet {name} { puts $name }\n", &registry);
//! let model = analyze(&parsed, &registry);
//! assert_eq!(model.procs.len(), 1);
//! assert_eq!(model.procs[0].name.as_deref(), Some("greet"));
//! ```

mod after;
mod bind;
mod build;
mod commands;
mod complete;
mod model;
mod names;
mod navigate;
mod oo;
mod paths;
mod references;
mod shadow;
mod signature;
mod summary;
pub mod testing;
mod tokens;
mod vars;
mod workspace;
mod writers;

pub use after::{calls_after, cancelled_scripts};
pub use build::{Analyzed, analyze, ensembles_own};
pub use commands::{CommandFacts, Stop, command_facts};
pub use complete::{Completion, CompletionKind, Completions};
pub use model::{
    Cause, ClassDef, Command, CommandId, Constructor, DynamicParts, FileModel, Guard, MethodDef,
    NameRef, ObjectDef, Param, Placement, PossibleCommand, PossibleScript, ProcDef, ProcId, Reach,
    Scope, ScopeId, ScopeKind, TailCall, Target, UnresolvedClass, VarEvent, VarEventKind, VarShape,
    same_params,
};
pub use names::{is_identifier, qualify, tail, var_name_parts};
pub use navigate::{
    ClassInfo, Member, MemberKind, MethodTarget, Named, Navigation, Outline, OutlineKind, Owner,
    ProcInfo, Referent, Site, VariableInfo, VariableKind, WorkspaceSymbol, outline,
};
pub use paths::normalize_path;
pub use references::{Callee, Caller, Edit, Refusal, Use, UseKind, Uses};
pub use shadow::{Parsed, Shadow, is_shadowed, parse_source};
pub use signature::{SignatureHelp, usage_text};
pub use summary::{FileSummary, Require, redefined_commands, runs_unread_code};
pub use tokens::{Token, TokenKind};
pub use workspace::{
    BUNDLED_PACKAGES, ClassView, Ctor, FileContext, KNOWN_PACKAGES, Loads, Membership, MethodInfo,
    MissingPackage, MissingSource, Resolved, Source, SummaryCache, Updated, Workspace,
    WorkspaceHost, WorkspaceOptions, may_provide,
};
pub use writers::GlobalWriters;
