//! What the next word of a command may be, for completion.

use plume_syntax::{Dialect, WordShape};

use crate::bind::{Found, find_name, is_option};
use crate::handlers::control::{AFTER_SUBCOMMANDS, switch_options};
use crate::handlers::{named_var, script, write_var};
use crate::model::{Arg, ArgType, Arity, CommandSig, Form, Handler, SigBody};
use crate::registry::Registry;

/// What the word after the given ones of a command may be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NextWord<'r> {
    /// The subcommands of the deepest ensemble the words name.
    pub subcommands: Vec<&'r CommandSig>,
    /// The options a form still takes, as written, each once.
    pub options: Vec<&'r str>,
    /// The fixed words of an irregular command (`then`, `elseif`, `on`).
    pub keywords: Vec<&'static str>,
    /// The type of the next positional argument, or of the value of the
    /// option before it.
    pub arg: Option<ArgType>,
}

impl Registry {
    /// What the word after `words` may be. `words` are the words before the
    /// one being completed, the command word first. `None` for an unknown
    /// command. A word the call gives that isn't a literal, or that no
    /// subcommand or option matches, leaves nothing to offer after it.
    #[must_use]
    pub fn next_word(&self, dialect: Dialect, words: &[WordShape]) -> Option<NextWord<'_>> {
        let sig = self.lookup(dialect, words.first()?.value()?)?;
        if words.iter().any(|w| w.expanded) {
            return Some(NextWord::default());
        }
        Some(next_in(sig, words, 1))
    }
}

/// What follows `words[..first]`, which name `sig`.
fn next_in<'r>(sig: &'r CommandSig, words: &[WordShape], first: usize) -> NextWord<'r> {
    match &sig.body {
        SigBody::Subcommands(subs) => {
            let Some(word) = words.get(first) else {
                return NextWord {
                    subcommands: subs.iter().collect(),
                    ..NextWord::default()
                };
            };
            let Some(name) = word.value() else {
                return NextWord::default();
            };
            match find_name(subs.iter().map(|s| (s.name.as_str(), s.exact)), name) {
                Found::One(i) => next_in(&subs[i], words, first + 1),
                Found::Ambiguous | Found::None => NextWord::default(),
            }
        }
        SigBody::Handler(handler) => handler_next(*handler, words, first),
        SigBody::Forms(forms) => {
            let given = &words[first.min(words.len())..];
            let mut next = NextWord::default();
            for form in forms {
                let Some((options, arg)) = form_next(form, given) else {
                    continue;
                };
                for option in options {
                    if !next.options.contains(&option) {
                        next.options.push(option);
                    }
                }
                if next.arg.is_none() {
                    next.arg = arg;
                }
            }
            next
        }
    }
}

/// What `form` takes after `given`: its options and the type of the next
/// positional argument or option value. `None` when the words don't fit it.
fn form_next<'r>(form: &'r Form, given: &[WordShape]) -> Option<(Vec<&'r str>, Option<ArgType>)> {
    let k = given.len();
    if k < form.options_after {
        return Some((Vec::new(), form.args.get(k).map(|a| a.ty.clone())));
    }
    let mut i = form.options_after;
    let mut seen = vec![false; form.options.len()];
    let mut ended = false;
    if !form.options.is_empty() || form.end_of_options {
        while i < k {
            // A word that isn't literal may be options: stop reading them.
            let Some(text) = given[i].value() else {
                break;
            };
            if form.end_of_options && text == "--" {
                i += 1;
                ended = true;
                break;
            }
            if !is_option(text) {
                break;
            }
            let Found::One(index) = find_name(
                form.options.iter().map(|o| (o.name.as_str(), o.exact)),
                text,
            ) else {
                return None;
            };
            seen[index] = true;
            i += 1;
            if let Some(ty) = &form.options[index].value {
                if i >= k {
                    return Some((Vec::new(), Some(ty.clone())));
                }
                i += 1;
            }
        }
    }
    let rest = form.args.get(form.options_after..).unwrap_or(&[]);
    let options = if i == k && !ended {
        form.options
            .iter()
            .zip(&seen)
            .filter(|(o, seen)| o.repeatable || !**seen)
            .map(|(o, _)| o.name.as_str())
            .collect()
    } else {
        Vec::new()
    };
    Some((options, positional(rest, k - i)))
}

/// The type of the argument after `taken` words, read left to right.
fn positional(args: &[Arg], taken: usize) -> Option<ArgType> {
    let mut left = taken;
    for arg in args {
        if arg.arity == Arity::Variadic || left == 0 {
            return Some(arg.ty.clone());
        }
        left -= 1;
    }
    None
}

fn typed(arg: ArgType) -> NextWord<'static> {
    NextWord {
        arg: Some(arg),
        ..NextWord::default()
    }
}

fn keywords(words: &[&'static str]) -> NextWord<'static> {
    NextWord {
        keywords: words.to_vec(),
        ..NextWord::default()
    }
}

/// The commands that Rust binds. Only those with fixed words, `switch`'s
/// options and the names `variable` takes give anything.
fn handler_next<'r>(handler: Handler, words: &[WordShape], first: usize) -> NextWord<'r> {
    let given = &words[first.min(words.len())..];
    match handler {
        Handler::If => if_next(words, first),
        Handler::Try => try_next(words, first),
        Handler::Switch => {
            let form = Form {
                options: switch_options(),
                end_of_options: true,
                options_after: 0,
                args: vec![
                    Arg {
                        name: "string".to_owned(),
                        ty: ArgType::Value,
                        arity: Arity::Required,
                    },
                    Arg {
                        name: "arms".to_owned(),
                        ty: ArgType::Value,
                        arity: Arity::Variadic,
                    },
                ],
            };
            let Some((options, arg)) = form_next(&form, given) else {
                return NextWord::default();
            };
            // The options are the handler's own; they outlive the form.
            NextWord {
                options: options
                    .into_iter()
                    .filter_map(|name| {
                        crate::handlers::control::SWITCH_OPTIONS
                            .iter()
                            .map(|(n, _)| *n)
                            .find(|n| *n == name)
                    })
                    .collect(),
                arg,
                ..NextWord::default()
            }
        }
        Handler::After if given.is_empty() => keywords(&AFTER_SUBCOMMANDS),
        // `variable name value name value ...`
        Handler::Variable if given.len().is_multiple_of(2) => typed(ArgType::Var(named_var())),
        _ => NextWord::default(),
    }
}

fn lit(words: &[WordShape], i: usize) -> Option<&str> {
    words.get(i)?.value()
}

fn if_next<'r>(words: &[WordShape], first: usize) -> NextWord<'r> {
    let len = words.len();
    let mut i = first;
    if i >= len {
        return typed(ArgType::Expr);
    }
    i += 1;
    loop {
        // The word at `i` is `then` or a body.
        if i >= len {
            return NextWord {
                keywords: vec!["then"],
                arg: Some(script()),
                ..NextWord::default()
            };
        }
        if lit(words, i) == Some("then") {
            i += 1;
            if i >= len {
                return typed(script());
            }
        }
        i += 1;
        if i >= len {
            return keywords(&["elseif", "else"]);
        }
        match lit(words, i) {
            Some("elseif") => {
                i += 1;
                if i >= len {
                    return typed(ArgType::Expr);
                }
                i += 1;
            }
            Some("else") => {
                return if i + 1 >= len {
                    typed(script())
                } else {
                    NextWord::default()
                };
            }
            _ => return NextWord::default(),
        }
    }
}

fn try_next<'r>(words: &[WordShape], first: usize) -> NextWord<'r> {
    let len = words.len();
    let mut i = first;
    if i >= len {
        return typed(script());
    }
    i += 1;
    loop {
        if i >= len {
            return keywords(&["on", "trap", "finally"]);
        }
        let left = len - i;
        match lit(words, i) {
            Some("on" | "trap") => match left {
                1 => return typed(ArgType::Value),
                2 => return typed(ArgType::VarList(write_var())),
                3 => return typed(script()),
                _ => i += 4,
            },
            Some("finally") if left == 1 => return typed(script()),
            _ => return NextWord::default(),
        }
    }
}
