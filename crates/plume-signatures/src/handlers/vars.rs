use crate::binding::Binding;
use crate::model::{ArgType, ScriptContext};

use super::{Call, Level, is_level, level, named_var, write_var};

pub(super) fn variable(mut c: Call) -> Binding {
    let len = c.words.len();
    if c.n() == 0 {
        return c.wrong(None);
    }
    for i in (c.first..len).step_by(2) {
        if i + 1 < len {
            c.arg(i, ArgType::Var(write_var()));
            c.arg(i + 1, ArgType::Value);
        } else {
            // A trailing name with no value is declared, not assigned.
            c.arg(i, ArgType::Var(named_var()));
        }
    }
    c.done()
}

pub(super) fn upvar(mut c: Call) -> Binding {
    let len = c.words.len();
    let mut i = c.first;
    // A dynamic first word is a level when that leaves whole pairs.
    let level = match c.lit(i) {
        Some(text) => is_level(text),
        None => c.n() % 2 == 1,
    };
    if level {
        c.arg(i, ArgType::Value);
        i += 1;
    }
    let pairs = len.saturating_sub(i);
    if pairs == 0 || pairs % 2 == 1 {
        return c.wrong(None);
    }
    for at in (i..len).step_by(2) {
        c.arg(at, ArgType::Value);
        c.arg(at + 1, ArgType::Var(named_var()));
    }
    c.done()
}

/// `namespace upvar ns ?nsVar localVar ...?`
pub(super) fn namespace_upvar(mut c: Call) -> Binding {
    let len = c.words.len();
    if c.n() & 1 == 0 {
        return c.wrong(None);
    }
    c.arg(c.first, ArgType::Value);
    for at in (c.first + 1..len).step_by(2) {
        c.arg(at, ArgType::Value);
        c.arg(at + 1, ArgType::Var(named_var()));
    }
    c.done()
}

pub(super) fn uplevel(mut c: Call) -> Binding {
    let len = c.words.len();
    let mut i = c.first;
    // The frame the script runs in: the caller's, without a level.
    let mut context = ScriptContext::Caller;
    match c.lit(i) {
        None if c.n() >= 2 => return c.dynamic(),
        Some(text) if is_level(text) => {
            context = match level(text) {
                Some(Level::Absolute(0)) => ScriptContext::Global,
                // `uplevel 0` is the frame the command is in.
                Some(Level::Relative(0)) => ScriptContext::Same,
                _ => ScriptContext::Caller,
            };
            c.arg(i, ArgType::Value);
            i += 1;
        }
        _ => {}
    }
    match len.saturating_sub(i) {
        0 => return c.wrong(None),
        1 => c.arg(i, ArgType::Script(context)),
        _ => (i..len).for_each(|at| c.arg(at, ArgType::Value)),
    }
    c.done()
}
