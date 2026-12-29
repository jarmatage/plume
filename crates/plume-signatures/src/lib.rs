//! Command signatures as data: a model, a TOML loader, and a registry.
//!
//! ```
//! let registry = plume_signatures::Registry::bundled();
//! assert!(registry.get("puts").is_some());
//! assert!(registry.get("no_such_command").is_none());
//! ```

mod bind;
mod binding;
mod classify;
mod explain;
mod handlers;
mod load;
mod model;
mod next;
mod registry;
mod usage;
mod values;

pub use binding::{BindError, BindErrorKind, BindStatus, Binding, Role};
pub use classify::arg_kind;
pub use handlers::{Level, is_level, level, literal_bool};
pub use load::{SignatureError, parse_signatures};
pub use model::{
    Arg, ArgType, Arity, Choices, CommandSig, Form, Handler, LiteralKind, OptionSpec,
    ScriptContext, SigBody, VarAccess, VarRef,
};
pub use next::NextWord;
pub use registry::Registry;
pub use usage::Usage;
pub use values::{LiteralError, is_word, literal_errors, math_arity};
