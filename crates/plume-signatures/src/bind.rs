//! The generic data binder: maps a command's words onto a signature.

use plume_syntax::{Dialect, WordShape};

use crate::binding::{BindError, BindErrorKind, BindStatus, Binding, Role};
use crate::handlers;
use crate::model::{Arg, ArgType, Arity, Choices, CommandSig, Form, OptionSpec, SigBody};
use crate::registry::Registry;

/// Binds `words[first..]` against `sig`. `roles[..first]` is already filled
/// in; handlers call this again for the commands nested in their words.
pub(crate) fn bind_sig(
    reg: &Registry,
    dialect: Dialect,
    sig: &CommandSig,
    words: &[WordShape],
    first: usize,
    mut roles: Vec<Role>,
) -> Binding {
    match &sig.body {
        SigBody::Subcommands(subs) => {
            let Some(word) = words.get(first) else {
                // No subcommand word: the default subcommand binds with no words.
                let default = sig
                    .default_subcommand
                    .as_deref()
                    .and_then(|d| subs.iter().find(|s| s.name == d));
                return match default {
                    Some(sub) => bind_sig(reg, dialect, sub, words, first, roles),
                    None => fail(roles, first, BindErrorKind::WrongArgs, None),
                };
            };
            let Some(name) = word.value() else {
                return abstain(roles, first, BindStatus::Dynamic);
            };
            match find_name(subs.iter().map(|s| (s.name.as_str(), s.exact)), name) {
                Found::One(i) => {
                    roles[first] = Role::Subcommand;
                    bind_sig(reg, dialect, &subs[i], words, first + 1, roles)
                }
                Found::Ambiguous => fail(
                    roles,
                    first,
                    BindErrorKind::AmbiguousSubcommand,
                    Some(first),
                ),
                Found::None => fail(roles, first, BindErrorKind::UnknownSubcommand, Some(first)),
            }
        }
        SigBody::Handler(handler) => handlers::run(*handler, reg, dialect, words, first, roles),
        SigBody::Forms(forms) => {
            let mut dynamic = None;
            let mut first_error = None;
            for form in forms {
                let binding = bind_form(form, words, first, roles.clone());
                match binding.status {
                    BindStatus::Complete => return binding,
                    BindStatus::Dynamic => {
                        dynamic.get_or_insert(binding);
                    }
                    BindStatus::Error(_) => {
                        first_error.get_or_insert(binding);
                    }
                }
            }
            dynamic.or(first_error).unwrap_or(Binding {
                roles,
                status: BindStatus::Complete,
            })
        }
    }
}

/// Binds one form. Anything but a complete binding leaves every role from
/// `first` on unbound, so callers never act on a call that might be wrong.
pub(crate) fn bind_form(
    form: &Form,
    words: &[WordShape],
    first: usize,
    roles: Vec<Role>,
) -> Binding {
    if words[first.min(words.len())..].iter().any(|w| w.expanded) {
        return abstain(roles, first, BindStatus::Dynamic);
    }
    let mut roles = roles;
    let mut i = first;

    // Positional args that come before the options.
    if words.len() - i.min(words.len()) < form.options_after {
        return fail(roles, first, BindErrorKind::WrongArgs, None);
    }
    for arg in form.args.iter().take(form.options_after) {
        let Some(role) = arg_role(&arg.ty, &words[i]) else {
            return fail(roles, first, BindErrorKind::WrongArgs, Some(i));
        };
        roles[i] = role;
        i += 1;
    }
    let rest_args = form.args.get(form.options_after..).unwrap_or(&[]);
    let req = rest_args
        .iter()
        .filter(|a| a.arity == Arity::Required)
        .count();

    let scan = match scan_options(form, words, i, req, &mut roles) {
        Ok(scan) => scan,
        Err((kind, word)) => return fail(roles, first, kind, word),
    };
    i = scan.next;
    let dynamic_stop = scan.dynamic_stop;
    let missing = form
        .options
        .iter()
        .zip(&scan.seen)
        .any(|(o, s)| o.required && !s);
    if missing {
        if dynamic_stop {
            return abstain(roles, first, BindStatus::Dynamic);
        }
        return fail(roles, first, BindErrorKind::MissingOption, None);
    }

    // Positional args take the rest, Tcl-style: required ones first claim a
    // word each, and what's left over goes to optional and variadic args.
    let n = words.len().saturating_sub(i);
    if n < req {
        return fail(roles, first, BindErrorKind::WrongArgs, None);
    }
    let mut extra = n - req;
    for arg in rest_args {
        let take = take_count(arg, &mut extra);
        for _ in 0..take {
            if i < words.len() {
                let Some(role) = arg_role(&arg.ty, &words[i]) else {
                    return fail(roles, first, BindErrorKind::WrongArgs, Some(i));
                };
                roles[i] = role;
                i += 1;
            }
        }
    }
    if i < words.len() {
        if dynamic_stop {
            return abstain(roles, first, BindStatus::Dynamic);
        }
        return fail(roles, first, BindErrorKind::WrongArgs, Some(i));
    }
    Binding {
        roles,
        status: BindStatus::Complete,
    }
}

/// The role of a positional word of type `ty`; `None` for a literal that
/// isn't the fixed word the form wants there.
fn arg_role(ty: &ArgType, word: &WordShape) -> Option<Role> {
    let ArgType::Keyword(choices) = ty else {
        return Some(Role::Arg(ty.clone()));
    };
    word.value()
        .is_none_or(|text| choices.find(text).is_some())
        .then_some(Role::Keyword)
}

impl Choices {
    /// The word `text` is, or is a unique prefix of; an empty word is a
    /// prefix of none.
    pub(crate) fn find(&self, text: &str) -> Option<&str> {
        match find_name(self.words.iter().map(|w| (w.as_str(), self.exact)), text) {
            Found::One(i) if !text.is_empty() || self.words[i].is_empty() => Some(&self.words[i]),
            _ => None,
        }
    }
}

/// Where option scanning stopped.
pub(crate) struct Scan {
    pub next: usize,
    /// A non-literal word ended the scan, so more options may follow.
    pub dynamic_stop: bool,
    /// Parallel to `form.options`.
    pub seen: Vec<bool>,
}

/// Binds the options of `form` starting at word `i`, writing their roles.
/// Scanning goes on while more than `req` words remain, so the words the
/// positional args need are never taken. Errors name the offending word.
pub(crate) fn scan_options(
    form: &Form,
    words: &[WordShape],
    mut i: usize,
    req: usize,
    roles: &mut [Role],
) -> Result<Scan, (BindErrorKind, Option<usize>)> {
    let mut dynamic_stop = false;
    let mut seen = vec![false; form.options.len()];
    if !form.options.is_empty() || form.end_of_options {
        while words.len() - i.min(words.len()) > req {
            let Some(text) = words[i].value() else {
                dynamic_stop = true;
                break;
            };
            if form.end_of_options && text == "--" {
                roles[i] = Role::EndOfOptions;
                i += 1;
                break;
            }
            if !is_option(text) {
                break;
            }
            let index = match find_name(
                form.options.iter().map(|o| (o.name.as_str(), o.exact)),
                text,
            ) {
                Found::One(index) => index,
                Found::Ambiguous => return Err((BindErrorKind::AmbiguousOption, Some(i))),
                Found::None => return Err((BindErrorKind::UnknownOption, Some(i))),
            };
            let option: &OptionSpec = &form.options[index];
            seen[index] = true;
            roles[i] = Role::Option;
            i += 1;
            if let Some(ty) = &option.value {
                if i >= words.len() {
                    return Err((BindErrorKind::MissingOptionValue, Some(i - 1)));
                }
                roles[i] = Role::OptionValue(ty.clone());
                i += 1;
            }
        }
    }
    Ok(Scan {
        next: i,
        dynamic_stop,
        seen,
    })
}

/// How many words `arg` takes, given `extra` words beyond the required ones.
pub(crate) fn take_count(arg: &Arg, extra: &mut usize) -> usize {
    match arg.arity {
        Arity::Required => 1,
        Arity::Optional if *extra > 0 => {
            *extra -= 1;
            1
        }
        Arity::Optional => 0,
        Arity::Variadic => std::mem::take(extra),
    }
}

/// A `-` followed by an ASCII letter. Anything else (`-1`, `-`, `--`) is a
/// value, never an option.
pub(crate) fn is_option(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next() == Some('-') && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
}

pub(crate) enum Found {
    One(usize),
    Ambiguous,
    None,
}

/// An exact match, else the only name `word` is a prefix of. `names` are
/// `(name, exact)` pairs: an exact name matches only in full.
pub(crate) fn find_name<'a>(names: impl Iterator<Item = (&'a str, bool)>, word: &str) -> Found {
    let mut prefixed = None;
    let mut count = 0;
    for (i, (name, exact)) in names.enumerate() {
        if name == word {
            return Found::One(i);
        }
        if !exact && name.starts_with(word) {
            prefixed = Some(i);
            count += 1;
        }
    }
    match (count, prefixed) {
        (1, Some(i)) => Found::One(i),
        (0, _) => Found::None,
        _ => Found::Ambiguous,
    }
}

/// Unbinds every role from `first` on; the roles before it (the command and
/// any subcommands, plus whatever the caller already bound) are kept.
pub(crate) fn abstain(mut roles: Vec<Role>, first: usize, status: BindStatus) -> Binding {
    for role in roles.iter_mut().skip(first) {
        *role = Role::Unbound;
    }
    Binding { roles, status }
}

pub(crate) fn fail(
    roles: Vec<Role>,
    first: usize,
    kind: BindErrorKind,
    word: Option<usize>,
) -> Binding {
    abstain(roles, first, BindStatus::Error(BindError { kind, word }))
}
