//! Which literal arguments Tcl 8.6 always rejects, and in what words.
//!
//! Everything here follows tclsh 8.6.14. A word that some call could still
//! accept is never reported: an integer too big for the command, say.

mod format;
mod number;
mod regexp;

pub(crate) use number::is_integer;
pub use number::is_word;

use plume_syntax::{ListError, WordShape, read_list};

use crate::binding::{BindStatus, Binding, Role};
use crate::model::{ArgType, Choices, LiteralKind};

/// A literal word that the command can't accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiteralError {
    /// The word.
    pub word: usize,
    /// What Tcl says about it.
    pub message: String,
}

/// The words of a call, bound as `binding`, that Tcl rejects for what they
/// say, in order. Only literal words are judged, and none of a call that
/// isn't bound completely.
///
/// ```
/// use plume_signatures::{Registry, literal_errors};
/// use plume_syntax::{Dialect, WordShape};
///
/// let words: Vec<WordShape> = ["string", "repeat", "a", "b"]
///     .map(|text| WordShape {
///         literal: Some(text.to_owned()),
///         braced: false,
///         expanded: false,
///     })
///     .to_vec();
/// let binding = Registry::bundled().bind(Dialect::Tcl, &words).unwrap();
/// let errors = literal_errors(&words, &binding);
/// assert_eq!(errors[0].word, 3);
/// assert_eq!(errors[0].message, "expected integer but got \"b\"");
/// ```
#[must_use]
pub fn literal_errors(words: &[WordShape], binding: &Binding) -> Vec<LiteralError> {
    if binding.status != BindStatus::Complete {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(role) = binding.roles.get(i) {
        match role {
            Role::Arg(ArgType::Literal(
                kind @ (LiteralKind::ReturnOptions | LiteralKind::ChannelOptions),
            )) => {
                let len = binding.roles[i..].iter().take_while(|r| *r == role).count();
                let run = words.get(i..i + len).unwrap_or(&[]);
                let found = if *kind == LiteralKind::ReturnOptions {
                    return_options(run)
                } else {
                    channel_options(run)
                };
                out.extend(found.into_iter().map(|e| LiteralError {
                    word: i + e.word,
                    ..e
                }));
                i += len;
                continue;
            }
            Role::Arg(ArgType::Literal(LiteralKind::SortList)) => {
                out.extend(sort_list(words, binding, i));
            }
            // White space and comments don't count there.
            Role::Arg(ArgType::Literal(LiteralKind::Regexp))
                if has_option(words, binding, "-expanded") => {}
            Role::Arg(ty) | Role::OptionValue(ty) => {
                let after = words.len().saturating_sub(i + 1);
                if let Some(text) = words.get(i).and_then(WordShape::value)
                    && let Some(message) = word_error(ty, text, after)
                {
                    out.push(LiteralError { word: i, message });
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// How many arguments the Tcl 8.6 math function `name` takes: the fewest,
/// and the most (`None`: no limit). `None` for a function Tcl doesn't have.
#[must_use]
pub fn math_arity(name: &str) -> Option<(usize, Option<usize>)> {
    Some(match name {
        "rand" => (0, Some(0)),
        "max" | "min" => (1, None),
        "atan2" | "fmod" | "hypot" | "pow" => (2, Some(2)),
        "abs" | "acos" | "asin" | "atan" | "bool" | "ceil" | "cos" | "cosh" | "double"
        | "entier" | "exp" | "floor" | "int" | "isqrt" | "log" | "log10" | "round" | "sin"
        | "sinh" | "sqrt" | "srand" | "tan" | "tanh" | "wide" => (1, Some(1)),
        _ => return None,
    })
}

/// What is wrong with the literal `text` as a word of type `ty`, which
/// `after` words follow.
fn word_error(ty: &ArgType, text: &str, after: usize) -> Option<String> {
    let kind = match ty {
        ArgType::Literal(kind) => kind,
        ArgType::SwitchArms => return switch_arms(text),
        _ => return None,
    };
    match kind {
        LiteralKind::Integer => number::integer_error(text),
        LiteralKind::Index => number::index_error(text),
        LiteralKind::IndexList => match read_list(text) {
            Ok(indexes) => indexes.iter().find_map(|i| number::index_error(i)),
            Err(_) => number::index_error(text),
        },
        LiteralKind::Boolean => number::boolean_error(text),
        LiteralKind::Dict => even(text, "dict", "missing value to go with key"),
        LiteralKind::EvenList => even(text, "list", "list must have an even number of elements"),
        LiteralKind::CharMap => even(text, "list", "char map list unbalanced"),
        LiteralKind::Choice(choices) => choice_error(choices, text),
        LiteralKind::AccessMode => access_mode(text),
        LiteralKind::CompletionCode => completion_code(text),
        LiteralKind::FormatString => format::format_error(text, after),
        LiteralKind::ScanFormat => format::scan_error(text, after),
        LiteralKind::Regexp => regexp::regexp_error(text),
        LiteralKind::Encoding => encoding_error(text),
        LiteralKind::ReturnOptions | LiteralKind::ChannelOptions | LiteralKind::SortList => None,
    }
}

/// Whether the call has the option `name`, or a word that may be short for
/// it.
fn has_option(words: &[WordShape], binding: &Binding, name: &str) -> bool {
    words.iter().zip(&binding.roles).any(|(word, role)| {
        *role == Role::Option && word.value().is_none_or(|text| name.starts_with(text))
    })
}

/// The error of word `at`, the list of an `lsort`: an element that isn't the
/// number `-integer` or `-real` says it is. With an option that sorts by
/// something else than whole elements, or in another way, nothing is said.
fn sort_list(words: &[WordShape], binding: &Binding, at: usize) -> Option<LiteralError> {
    let others = ["-index", "-stride", "-command", "-dictionary", "-ascii"];
    if others.iter().any(|name| has_option(words, binding, name)) {
        return None;
    }
    let integers = has_option(words, binding, "-integer");
    let reals = has_option(words, binding, "-real");
    let elements = read_list(words.get(at)?.value()?).ok()?;
    let message = match (integers, reals) {
        (true, false) => elements.iter().find_map(|e| number::integer_error(e)),
        (false, true) => elements
            .iter()
            .find(|e| number::is_word(e))
            .map(|e| format!("expected floating-point number but got \"{e}\"")),
        _ => None,
    }?;
    Some(LiteralError { word: at, message })
}

/// Other spellings of encodings, which Tcl 8.6 doesn't know: it looks for a
/// file of that very name.
const ENCODINGS: [(&str, &str); 9] = [
    ("utf8", "utf-8"),
    ("UTF8", "utf-8"),
    ("UTF-8", "utf-8"),
    ("latin1", "iso8859-1"),
    ("latin-1", "iso8859-1"),
    ("iso-8859-1", "iso8859-1"),
    ("ISO-8859-1", "iso8859-1"),
    ("ISO8859-1", "iso8859-1"),
    ("us-ascii", "ascii"),
];

/// What is wrong with the name of an encoding. The names depend on the
/// installation, so only well-known misnomers are.
fn encoding_error(text: &str) -> Option<String> {
    let (_, name) = ENCODINGS.iter().find(|(wrong, _)| *wrong == text)?;
    Some(format!(
        "unknown encoding \"{text}\"; did you mean \"{name}\"?"
    ))
}

/// What is wrong with a list, called `what`, whose elements come in pairs;
/// `odd` when one is left over.
fn even(text: &str, what: &str, odd: &str) -> Option<String> {
    match read_list(text) {
        Ok(elements) => (elements.len() % 2 == 1).then(|| odd.to_owned()),
        Err(e) => Some(list_error(&e, what)),
    }
}

fn list_error(error: &ListError, what: &str) -> String {
    match error {
        ListError::OpenBrace => format!("unmatched open brace in {what}"),
        ListError::OpenQuote => format!("unmatched open quote in {what}"),
        ListError::AfterBrace(text) => {
            format!("{what} element in braces followed by \"{text}\" instead of space")
        }
        ListError::AfterQuote(text) => {
            format!("{what} element in quotes followed by \"{text}\" instead of space")
        }
    }
}

/// What is wrong with the arm list of `switch`. A malformed list is the
/// parser's error.
fn switch_arms(text: &str) -> Option<String> {
    let elements = read_list(text).ok()?;
    if elements.is_empty() {
        return Some(
            "wrong # args: should be \"switch ?-option ...? string \
             {?pattern body ...? ?default body?}\""
                .to_owned(),
        );
    }
    if elements.len().is_multiple_of(2) {
        return None;
    }
    let comment = elements.iter().step_by(2).any(|e| e.starts_with('#'));
    Some(if comment {
        "extra switch pattern with no body, this may be due to a comment \
         incorrectly placed outside of a switch body"
            .to_owned()
    } else {
        "extra switch pattern with no body".to_owned()
    })
}

/// What is wrong with a word that has to be one of `choices`, as
/// `Tcl_GetIndexFromObj` says it.
fn choice_error(choices: &Choices, text: &str) -> Option<String> {
    if choices.find(text).is_some() {
        return None;
    }
    let begun = choices.words.iter().filter(|w| w.starts_with(text)).count();
    let how = if begun > 1 && !choices.exact {
        "ambiguous"
    } else {
        "bad"
    };
    let words: Vec<&str> = choices.words.iter().map(String::as_str).collect();
    Some(format!(
        "{how} {} \"{text}\": must be {}",
        choices.noun,
        one_of(&words)
    ))
}

/// `a`, `a or b`, `a, b, or c`, in the order given.
fn one_of(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [a, b] => format!("{a} or {b}"),
        [init @ .., last] => format!("{}, or {last}", init.join(", ")),
    }
}

/// What is wrong with the access mode of `open`: `r`, `w` or `a` with `+`
/// and `b` in either order, or a list of POSIX flags.
fn access_mode(text: &str) -> Option<String> {
    const FLAGS: [&str; 10] = [
        "RDONLY", "WRONLY", "RDWR", "APPEND", "BINARY", "CREAT", "EXCL", "NOCTTY", "NONBLOCK",
        "TRUNC",
    ];
    if text.starts_with(|c: char| c.is_ascii_lowercase()) {
        let valid =
            text.starts_with(['r', 'w', 'a']) && matches!(&text[1..], "" | "+" | "b" | "+b" | "b+");
        return (!valid).then(|| format!("illegal access mode \"{text}\""));
    }
    let flags = match read_list(text) {
        Ok(flags) => flags,
        Err(e) => return Some(list_error(&e, "list")),
    };
    if let Some(bad) = flags.iter().find(|f| !FLAGS.contains(&f.as_str())) {
        return Some(format!(
            "invalid access mode \"{bad}\": must be {}",
            one_of(&FLAGS)
        ));
    }
    (!flags.iter().any(|f| FLAGS[..3].contains(&f.as_str())))
        .then(|| "access mode must include either RDONLY, WRONLY, or RDWR".to_owned())
}

/// What is wrong with a completion code; its words match in full only.
fn completion_code(text: &str) -> Option<String> {
    let valid = matches!(text, "ok" | "error" | "return" | "break" | "continue")
        || number::integer_error(text).is_none();
    (!valid).then(|| {
        format!(
            "bad completion code \"{text}\": must be ok, error, return, break, continue, or an integer"
        )
    })
}

/// The errors of the words of `return`. An option is any word, matched in
/// full; a computed one may be `-code`, `-options` may hold it, and of two
/// the last counts.
fn return_options(words: &[WordShape]) -> Vec<LiteralError> {
    let pairs = words.as_chunks::<2>().0;
    if pairs
        .iter()
        .any(|[name, _]| name.value().is_none_or(|n| n == "-options"))
    {
        return Vec::new();
    }
    let last = |option: &str| {
        let at = pairs
            .iter()
            .rposition(|[name, _]| name.value() == Some(option))?;
        Some((2 * at + 1, pairs[at][1].value()?))
    };
    let code = last("-code").and_then(|(word, text)| {
        let message = completion_code(text)?;
        Some(LiteralError { word, message })
    });
    let level = last("-level").and_then(|(word, text)| {
        let negative =
            text.trim_start().starts_with('-') && text.contains(|c| ('1'..='9').contains(&c));
        (number::integer_error(text).is_some() || negative).then(|| LiteralError {
            word,
            message: format!("bad -level value: expected non-negative integer but got \"{text}\""),
        })
    });
    let mut out: Vec<LiteralError> = code.into_iter().chain(level).collect();
    out.sort_by_key(|e| e.word);
    out
}

/// The options every channel has, with the shortest prefix Tcl takes.
const CHANNEL_OPTIONS: [(&str, usize); 5] = [
    ("-blocking", 3),
    ("-buffering", 8),
    ("-buffersize", 8),
    ("-encoding", 3),
    ("-translation", 2),
];

/// The errors of the words of `fconfigure` after the channel. The other
/// options depend on the channel's type.
fn channel_options(words: &[WordShape]) -> Vec<LiteralError> {
    let mut out = Vec::new();
    for (at, [name, value]) in words.as_chunks::<2>().0.iter().enumerate() {
        let (Some(name), Some(value)) = (name.value(), value.value()) else {
            continue;
        };
        let option = CHANNEL_OPTIONS
            .iter()
            .find(|(full, least)| name.len() >= *least && full.starts_with(name));
        let message = match option {
            Some(("-blocking", _)) => number::boolean_error(value),
            Some(("-buffersize", _)) => number::integer_error(value),
            Some(("-buffering", _)) => {
                let valid = !value.is_empty()
                    && ["full", "line", "none"]
                        .iter()
                        .any(|w| w.starts_with(value));
                (!valid).then(|| {
                    "bad value for -buffering: must be one of full, line, or none".to_owned()
                })
            }
            Some(("-encoding", _)) => encoding_error(value),
            Some(("-translation", _)) => translation(value),
            _ => None,
        };
        if let Some(message) = message {
            out.push(LiteralError {
                word: 2 * at + 1,
                message,
            });
        }
    }
    out
}

/// What is wrong with a `-translation`: one mode, or one for input and one
/// for output, of which a channel open one way reads only its own.
fn translation(text: &str) -> Option<String> {
    const MODES: [&str; 6] = ["auto", "binary", "cr", "lf", "crlf", "platform"];
    let modes = match read_list(text) {
        Ok(modes) => modes,
        Err(e) => return Some(list_error(&e, "list")),
    };
    if modes.is_empty() || modes.len() > 2 {
        return Some("bad value for -translation: must be a one or two element list".to_owned());
    }
    let valid = |m: &String| m.is_empty() || MODES.contains(&m.as_str());
    (!modes.iter().any(valid)).then(|| {
        format!(
            "bad value for -translation: must be one of {}",
            one_of(&MODES)
        )
    })
}
