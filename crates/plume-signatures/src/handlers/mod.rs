//! Rust handlers for the commands whose syntax data can't describe.
//!
//! A handler works like the data binder: an expanded word in its range makes
//! the call `Dynamic`, and any error or abstention leaves every role from
//! `first` on `Unbound`.

pub(crate) mod control;
pub(crate) mod dict;
mod oo;
mod vars;

pub use control::literal_bool;

use plume_syntax::{Dialect, WordShape};

use crate::bind::{abstain, fail};
use crate::binding::{BindErrorKind, BindStatus, Binding, Role};
use crate::model::{ArgType, Handler, ScriptContext, VarAccess, VarRef};
use crate::registry::Registry;

/// Binds `words[first..]` of a command whose signature is `handler`.
pub(crate) fn run(
    handler: Handler,
    reg: &Registry,
    dialect: Dialect,
    words: &[WordShape],
    first: usize,
    roles: Vec<Role>,
) -> Binding {
    if words.iter().skip(first).any(|w| w.expanded) {
        return abstain(roles, first, BindStatus::Dynamic);
    }
    let call = Call {
        words,
        first,
        roles,
    };
    match handler {
        Handler::If => control::if_(call, reg.reads_never_run()),
        Handler::Switch => control::switch(call),
        Handler::Try => control::try_(call),
        Handler::Foreach | Handler::Lmap => control::foreach(call),
        Handler::After => control::after(call),
        Handler::Variable => vars::variable(call),
        Handler::Upvar => vars::upvar(call),
        Handler::NamespaceUpvar => vars::namespace_upvar(call),
        Handler::Uplevel => vars::uplevel(call),
        Handler::DictUpdate => dict::update(call),
        Handler::DictFilter => dict::filter(call),
        Handler::OoDefine => oo::define(call, reg, dialect, "oo::define::", false),
        Handler::OoObjDefine => oo::define(call, reg, dialect, "oo::objdefine::", true),
        Handler::OoDefineSelf => oo::define_self(call, reg, dialect),
    }
}

/// A call being bound: its words and the roles filled in so far.
struct Call<'a> {
    words: &'a [WordShape],
    first: usize,
    roles: Vec<Role>,
}

impl Call<'_> {
    /// How many words the handler is responsible for.
    fn n(&self) -> usize {
        self.words.len().saturating_sub(self.first)
    }

    fn set(&mut self, i: usize, role: Role) {
        if let Some(slot) = self.roles.get_mut(i) {
            *slot = role;
        }
    }

    fn arg(&mut self, i: usize, ty: ArgType) {
        self.set(i, Role::Arg(ty));
    }

    fn keyword(&mut self, i: usize) {
        self.set(i, Role::Keyword);
    }

    fn lit(&self, i: usize) -> Option<&str> {
        self.words.get(i)?.value()
    }

    fn done(self) -> Binding {
        Binding {
            roles: self.roles,
            status: BindStatus::Complete,
        }
    }

    fn dynamic(self) -> Binding {
        abstain(self.roles, self.first, BindStatus::Dynamic)
    }

    fn fail(self, kind: BindErrorKind, word: Option<usize>) -> Binding {
        fail(self.roles, self.first, kind, word)
    }

    /// The call is malformed; `word` is the first offending word, if any.
    fn wrong(self, word: Option<usize>) -> Binding {
        self.fail(BindErrorKind::WrongArgs, word)
    }
}

pub(crate) fn script() -> ArgType {
    ArgType::Script(ScriptContext::Same)
}

/// A variable the command creates or assigns.
pub(crate) fn write_var() -> VarRef {
    VarRef {
        access: VarAccess::Write,
        creates: true,
    }
}

/// A variable that is only named (`upvar`'s local name).
pub(crate) fn named_var() -> VarRef {
    VarRef {
        access: VarAccess::Name,
        creates: true,
    }
}

/// A call level, as `upvar` and `uplevel` read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// That many frames up from the current one.
    Relative(u32),
    /// A frame counted from the global one: `#0` is the global frame.
    Absolute(u32),
}

/// The level `text` names, as Tcl 8.6's `TclObjGetFrame` reads it: an
/// optional `#`, then a `Tcl_GetInt` integer of at least 0 (`1`, `0x1`,
/// `+1`, ` 01 `, `#0`). `None` for any other word, those Tcl rejects as a
/// `bad level` (`08`, `1a`, `1.0`) included.
#[must_use]
pub fn level(text: &str) -> Option<Level> {
    match text.strip_prefix('#') {
        Some(rest) => non_negative(rest).map(Level::Absolute),
        None => non_negative(text).map(Level::Relative),
    }
}

/// The value of `text` as `Tcl_GetInt` reads it, when it isn't negative:
/// white space around an optional sign and digits, in the base a `0x`,
/// `0o`, `0b` or `0` prefix gives. Like Tcl, it takes magnitudes up to 32
/// bits and keeps them as a signed `int`.
fn non_negative(text: &str) -> Option<u32> {
    let text = text.trim_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (radix, digits) = match unsigned.get(..2) {
        Some("0x" | "0X") => (16, &unsigned[2..]),
        Some("0o" | "0O") => (8, &unsigned[2..]),
        Some("0b" | "0B") => (2, &unsigned[2..]),
        _ if unsigned.len() > 1 && unsigned.starts_with('0') => (8, &unsigned[1..]),
        _ => (10, unsigned),
    };
    // `from_str_radix` would take a second sign.
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let magnitude = u32::from_str_radix(digits, radix).ok()?;
    let value = if negative {
        magnitude.wrapping_neg()
    } else {
        magnitude
    };
    u32::try_from(value.cast_signed()).ok()
}

/// Whether `text` is a Tcl call level ([`level`]).
#[must_use]
pub fn is_level(text: &str) -> bool {
    level(text).is_some()
}
