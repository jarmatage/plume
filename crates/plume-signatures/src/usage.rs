//! Which line of a command's synopsis a call follows, and which word of that
//! line a position of the call is: what an editor shows while the call is
//! typed.

use std::ops::Range;

use plume_syntax::{Dialect, WordShape};

use crate::bind::{Found, bind_form, find_name, is_option, take_count};
use crate::binding::{BindStatus, Binding, Role};
use crate::model::{Arity, CommandSig, Form, SigBody};
use crate::registry::Registry;

/// How many words a call may still be missing and be read as the start of
/// one that fits.
const MISSING: usize = 6;

/// The usage of a call of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// The lines of the synopsis of the command or subcommand.
    pub lines: Vec<String>,
    /// The line that fits the words of the call.
    pub active_line: usize,
    /// The bytes of that line that name the word asked about, when the line
    /// names it.
    pub active: Option<Range<usize>>,
    /// The one-line description of the command or subcommand.
    pub summary: Option<String>,
}

/// The name a word of a call is bound to.
enum Bound {
    /// An argument, and how many of the arguments before it have its name.
    Arg(String, usize),
    /// An option.
    Option(String),
    /// The value of an option.
    Value(String),
}

impl Registry {
    /// The usage of the call of `words`, the command word first, at the word
    /// `at`, which may be one past the last: the next one to be typed.
    /// `None` for a command the registry doesn't know, or one with no
    /// synopsis.
    #[must_use]
    pub fn usage(&self, dialect: Dialect, words: &[WordShape], at: usize) -> Option<Usage> {
        let mut sig = self.lookup(dialect, words.first()?.value()?)?;
        let mut depth = 1;
        let mut shown = sig;
        while let SigBody::Subcommands(subs) = &sig.body
            && depth < at
            && let Some(name) = words.get(depth).and_then(WordShape::value)
            && let Found::One(i) = find_name(subs.iter().map(|s| (s.name.as_str(), s.exact)), name)
        {
            sig = &subs[i];
            depth += 1;
            if sig.synopsis.is_some() {
                shown = sig;
            }
        }
        let lines: Vec<String> = shown
            .synopsis
            .as_deref()?
            .lines()
            .map(str::to_owned)
            .collect();
        let bound = (at >= depth)
            .then(|| bound_at(sig, words, depth, at))
            .flatten();
        let typed: Vec<Option<&str>> = words.iter().take(at).map(WordShape::value).collect();
        let active_line = best_line(&lines, &typed, depth, bound.as_ref());
        let active = bound.and_then(|b| place(lines.get(active_line)?, depth, &b));
        Some(Usage {
            lines,
            active_line,
            active,
            summary: shown.summary.clone(),
        })
    }
}

/// What word `at` of the call is bound to by the first form of `sig` that
/// takes the words, with as few more as it needs.
fn bound_at(sig: &CommandSig, words: &[WordShape], depth: usize, at: usize) -> Option<Bound> {
    let SigBody::Forms(forms) = &sig.body else {
        return None;
    };
    let unknown = WordShape {
        literal: None,
        braced: false,
        expanded: false,
    };
    let mut padded = words.to_vec();
    if padded.len() <= at {
        padded.resize(at + 1, unknown.clone());
    }
    // A word that starts like an option of a form is one being typed,
    // whatever it would be bound to as the call stands.
    if let Some(text) = words.get(at).and_then(WordShape::value)
        && is_option(text)
        && let Some(name) = forms.iter().find_map(|form| {
            let names = form.options.iter().map(|o| (o.name.as_str(), o.exact));
            match find_name(names, text) {
                Found::One(i) => Some(form.options[i].name.clone()),
                _ => None,
            }
        })
    {
        return Some(Bound::Option(name));
    }
    for _ in 0..=MISSING {
        let found = forms.iter().find_map(|form| {
            let mut roles = vec![Role::Unbound; padded.len()];
            roles[0] = Role::Command;
            let binding = bind_form(form, &padded, depth, roles);
            (binding.status == BindStatus::Complete).then_some((form, binding))
        });
        if let Some((form, binding)) = found {
            return name_of(form, &binding, &padded, depth, at);
        }
        padded.push(unknown.clone());
    }
    None
}

/// The name `form` gives word `at`, bound as `binding`.
fn name_of(
    form: &Form,
    binding: &Binding,
    words: &[WordShape],
    depth: usize,
    at: usize,
) -> Option<Bound> {
    let option = |word: usize| {
        let text = words.get(word)?.value()?;
        let names = form.options.iter().map(|o| (o.name.as_str(), o.exact));
        match find_name(names, text) {
            Found::One(i) => Some(form.options[i].name.clone()),
            _ => None,
        }
    };
    match binding.roles.get(at)? {
        Role::Option => option(at).map(Bound::Option),
        Role::OptionValue(_) => option(at.checked_sub(1)?).map(Bound::Value),
        Role::Arg(_) | Role::Keyword => {
            let positional: Vec<usize> = (depth..binding.roles.len())
                .filter(|&i| matches!(binding.roles[i], Role::Arg(_) | Role::Keyword))
                .collect();
            let k = positional.iter().position(|&i| i == at)?;
            let required = form
                .args
                .iter()
                .filter(|a| a.arity == Arity::Required)
                .count();
            let mut extra = positional.len().saturating_sub(required);
            let mut end = 0;
            for (i, arg) in form.args.iter().enumerate() {
                end += take_count(arg, &mut extra);
                if k < end {
                    let before = form.args[..i].iter().filter(|a| a.name == arg.name);
                    return Some(Bound::Arg(arg.name.clone(), before.count()));
                }
            }
            None
        }
        _ => None,
    }
}

/// The words of a synopsis line and where they are, without the marks of an
/// optional or repeated one.
fn tokens(line: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices().chain([(line.len(), ' ')]) {
        if c.is_whitespace() {
            if let Some(from) = start.take() {
                let word = &line[from..i];
                let name = word.trim_matches(['?', '.']);
                if !name.is_empty() {
                    let at = from + word.find(name).unwrap_or(0);
                    out.push((at..at + name.len(), name));
                }
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    out
}

/// Where `line`, whose first `depth` words are the command's, names `bound`.
fn place(line: &str, depth: usize, bound: &Bound) -> Option<Range<usize>> {
    let tokens = tokens(line);
    let rest = tokens.get(depth..)?;
    match bound {
        Bound::Arg(name, nth) => rest
            .iter()
            .filter(|(_, word)| word == name)
            .nth(*nth)
            .or_else(|| rest.iter().find(|(_, word)| word == name))
            .map(|(at, _)| at.clone()),
        Bound::Option(name) => rest
            .iter()
            .find(|(_, word)| word == name)
            .map(|(at, _)| at.clone()),
        Bound::Value(option) => {
            let at = rest.iter().position(|(_, word)| word == option)?;
            let (value, name) = rest.get(at + 1)?;
            (!name.starts_with('-')).then(|| value.clone())
        }
    }
}

/// The line that follows the words typed: the most of its fixed words are
/// the call's, and then it names the word asked about.
fn best_line(
    lines: &[String],
    typed: &[Option<&str>],
    depth: usize,
    bound: Option<&Bound>,
) -> usize {
    let score = |line: &str| {
        let tokens = tokens(line);
        let fixed = typed
            .iter()
            .enumerate()
            .skip(depth)
            .filter(|&(i, word)| word.is_some() && tokens.get(i).map(|t| t.1) == *word)
            .count();
        let names = bound.is_some_and(|b| place(line, depth, b).is_some());
        (fixed, names)
    };
    let mut best = (0, score(lines.first().map_or("", String::as_str)));
    for (i, line) in lines.iter().enumerate().skip(1) {
        let s = score(line);
        if s > best.1 {
            best = (i, s);
        }
    }
    best.0
}
