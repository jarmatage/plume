use plume_syntax::Dialect;

use crate::bind::{Found, abstain, bind_sig, find_name};
use crate::binding::{BindErrorKind, BindStatus, Binding, Role};
use crate::model::ArgType;
use crate::registry::Registry;

use super::Call;

/// `oo::define cls script` or `oo::define cls defCmd args...`, and the same
/// for `oo::objdefine`. `prefix` is where the definition commands live.
pub(super) fn define(
    mut c: Call,
    reg: &Registry,
    dialect: Dialect,
    prefix: &str,
    object: bool,
) -> Binding {
    let first = c.first;
    match c.n() {
        0 | 1 => c.wrong(None),
        2 => {
            c.arg(first, ArgType::Value);
            c.arg(first + 1, script_type(object));
            c.done()
        }
        _ => {
            c.arg(first, ArgType::Value);
            definition(c, reg, dialect, prefix, first + 1)
        }
    }
}

/// `self` inside a class definition script: `self script` or `self defCmd
/// args...`, where the commands are those of `oo::objdefine`.
pub(super) fn define_self(mut c: Call, reg: &Registry, dialect: Dialect) -> Binding {
    let first = c.first;
    match c.n() {
        0 => c.done(),
        1 => {
            c.arg(first, script_type(true));
            c.done()
        }
        _ => definition(c, reg, dialect, "oo::objdefine::", first),
    }
}

fn script_type(object: bool) -> ArgType {
    if object {
        ArgType::OoObjDefineScript
    } else {
        ArgType::OoDefineScript
    }
}

/// Binds the definition command at word `at` (`method`, `superclass`, ...)
/// and its arguments. Like a subcommand, it can be abbreviated.
fn definition(c: Call, reg: &Registry, dialect: Dialect, prefix: &str, at: usize) -> Binding {
    let Some(word) = c.lit(at) else {
        return c.dynamic();
    };
    let names: Vec<&str> = reg
        .names()
        .filter_map(|name| name.strip_prefix(prefix))
        .collect();
    let sig = match find_name(names.iter().map(|n| (*n, false)), word) {
        Found::One(i) => reg.get(&format!("{prefix}{}", names[i])),
        Found::Ambiguous => return c.fail(BindErrorKind::AmbiguousSubcommand, Some(at)),
        Found::None => None,
    };
    let Some(sig) = sig else {
        return c.fail(BindErrorKind::UnknownSubcommand, Some(at));
    };
    let Call {
        words,
        first,
        mut roles,
    } = c;
    roles[at] = Role::Subcommand;
    let binding = bind_sig(reg, dialect, sig, words, at + 1, roles);
    if binding.status == BindStatus::Complete {
        return binding;
    }
    // A bad nested call takes the whole call down with it.
    abstain(binding.roles, first, binding.status)
}
