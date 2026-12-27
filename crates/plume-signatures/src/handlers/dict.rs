use crate::bind::{Found, find_name};
use crate::binding::{BindErrorKind, Binding};
use crate::model::{ArgType, LiteralKind, VarAccess, VarRef};

use super::{Call, script, write_var};

/// `dict update dictVar key var ?key var ...? body`
pub(super) fn update(mut c: Call) -> Binding {
    let n = c.n();
    if n < 4 || n % 2 == 1 {
        return c.wrong(None);
    }
    let len = c.words.len();
    let dict_var = VarRef {
        access: VarAccess::ReadWrite,
        creates: true,
    };
    c.arg(c.first, ArgType::Var(dict_var));
    for at in (c.first + 1..len - 1).step_by(2) {
        c.arg(at, ArgType::Value);
        c.arg(at + 1, ArgType::Var(write_var()));
    }
    c.arg(len - 1, script());
    c.done()
}

/// The filter types of `dict filter`.
pub(crate) const DICT_FILTER_TYPES: [&str; 3] = ["key", "script", "value"];

/// `dict filter dict key|script|value ...`
pub(super) fn filter(mut c: Call) -> Binding {
    let first = c.first;
    let len = c.words.len();
    if c.n() < 2 {
        return c.wrong(None);
    }
    c.arg(first, ArgType::Literal(LiteralKind::Dict));
    let Some(word) = c.lit(first + 1) else {
        return c.dynamic();
    };
    let kind = match find_name(DICT_FILTER_TYPES.into_iter().map(|t| (t, false)), word) {
        Found::One(i) => DICT_FILTER_TYPES[i],
        Found::Ambiguous => return c.fail(BindErrorKind::AmbiguousSubcommand, Some(first + 1)),
        Found::None => return c.fail(BindErrorKind::UnknownSubcommand, Some(first + 1)),
    };
    c.keyword(first + 1);
    if kind == "script" {
        if len != first + 4 {
            return c.wrong(None);
        }
        c.arg(first + 2, ArgType::VarList(write_var()));
        c.arg(first + 3, script());
    } else {
        (first + 2..len).for_each(|i| c.arg(i, ArgType::Value));
    }
    c.done()
}
