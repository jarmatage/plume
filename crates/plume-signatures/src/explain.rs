//! Messages and abbreviation expansions for bound commands.
//!
//! Both functions re-walk a binding the way the binder built it: from the
//! command word, every `Role::Subcommand` word descends into the signature it
//! names. The deepest signature reached is the innermost one.

use plume_syntax::{Dialect, WordShape};

use crate::bind::{Found, find_name};
use crate::binding::{BindErrorKind, BindStatus, Binding, Role};
use crate::handlers::control::{AFTER_SUBCOMMANDS, SWITCH_OPTIONS};
use crate::handlers::dict::DICT_FILTER_TYPES;
use crate::model::{CommandSig, Handler, SigBody};
use crate::registry::Registry;

/// A signature reached by following a binding's subcommand words.
struct Walk<'a> {
    /// The innermost signature.
    sig: &'a CommandSig,
    /// The command word and the subcommand words, as written.
    path: Vec<&'a str>,
    /// `(word index, full name)` for each subcommand word that isn't written
    /// in full.
    abbreviated: Vec<(usize, String)>,
    /// The command's signature name, then each subcommand's full name.
    names: Vec<String>,
}

/// The prefix of the definition commands a `Subcommand` word of `handler`
/// names, if it is one of the `TclOO` definition handlers.
fn define_prefix(handler: Handler) -> Option<&'static str> {
    match handler {
        Handler::OoDefine => Some("oo::define::"),
        Handler::OoObjDefine | Handler::OoDefineSelf => Some("oo::objdefine::"),
        _ => None,
    }
}

impl Registry {
    /// The message for a binding whose status is Error; None otherwise.
    pub fn error_message(
        &self,
        dialect: Dialect,
        words: &[WordShape],
        binding: &Binding,
    ) -> Option<String> {
        let BindStatus::Error(error) = &binding.status else {
            return None;
        };
        let walk = self.walk(dialect, words, binding)?;
        let sig = walk.sig;
        let word = error
            .word
            .and_then(|i| words.get(i))
            .and_then(WordShape::value)
            .unwrap_or_default();
        Some(match error.kind {
            BindErrorKind::WrongArgs => match &sig.synopsis {
                Some(synopsis) => format!("wrong # args: should be \"{synopsis}\""),
                None => format!("wrong # args for \"{}\"", walk.path.join(" ")),
            },
            BindErrorKind::UnknownSubcommand => match &sig.body {
                SigBody::Subcommands(subs) => {
                    let names = subs.iter().map(|s| s.name.clone()).collect();
                    format!(
                        "unknown subcommand \"{word}\": must be {}",
                        name_list(names, "or")
                    )
                }
                SigBody::Handler(Handler::After) => format!(
                    "bad argument \"{word}\": must be {}, or an integer",
                    AFTER_SUBCOMMANDS.join(", ")
                ),
                _ => format!("unknown subcommand \"{word}\""),
            },
            BindErrorKind::AmbiguousSubcommand => {
                let names = self.subcommand_candidates(sig, word);
                with_list(
                    format!("ambiguous subcommand \"{word}\""),
                    "could be",
                    names,
                )
            }
            // A handler's options aren't listed, only data signatures'.
            BindErrorKind::UnknownOption => {
                match option_names(sig).filter(|_| matches!(sig.body, SigBody::Forms(_))) {
                    Some(names) => with_list(
                        format!("bad option \"{word}\""),
                        "must be",
                        names.into_iter().map(|(name, _)| name).collect(),
                    ),
                    None => format!("bad option \"{word}\""),
                }
            }
            BindErrorKind::AmbiguousOption => {
                let names = option_names(sig)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(name, exact)| !exact && name.starts_with(word))
                    .map(|(name, _)| name)
                    .collect();
                with_list(format!("ambiguous option \"{word}\""), "could be", names)
            }
            BindErrorKind::MissingOptionValue => format!("option \"{word}\" needs a value"),
            BindErrorKind::MissingOption => {
                let required = match &sig.body {
                    SigBody::Forms(forms) => forms
                        .iter()
                        .find_map(|f| f.options.iter().find(|o| o.required)),
                    _ => None,
                };
                match required {
                    Some(option) => format!("missing required option \"{}\"", option.name),
                    None => "missing required option".to_string(),
                }
            }
        })
    }

    /// Words matched by a unique prefix rather than exactly, with the full
    /// name, for a Complete binding.
    pub fn abbreviations(
        &self,
        dialect: Dialect,
        words: &[WordShape],
        binding: &Binding,
    ) -> Vec<(usize, String)> {
        if binding.status != BindStatus::Complete {
            return Vec::new();
        }
        let Some(walk) = self.walk(dialect, words, binding) else {
            return Vec::new();
        };
        let mut out = walk.abbreviated;
        let options = option_names(walk.sig).unwrap_or_default();
        let types: &[&str] = match walk.sig.body {
            SigBody::Handler(Handler::DictFilter) => &DICT_FILTER_TYPES,
            _ => &[],
        };
        for (i, role) in binding.roles.iter().enumerate() {
            let Some(text) = words.get(i).and_then(WordShape::value) else {
                continue;
            };
            match role {
                Role::Option => {
                    if let Some(name) = unique_prefix(&options, text) {
                        out.push((i, name));
                    }
                }
                Role::Keyword => {
                    let names: Vec<(String, bool)> =
                        types.iter().map(|t| (t.to_string(), false)).collect();
                    if let Some(name) = unique_prefix(&names, text) {
                        out.push((i, name));
                    }
                }
                _ => {}
            }
        }
        out.sort_by_key(|(i, _)| *i);
        out
    }

    /// The command's signature name, then the full name of each subcommand
    /// word the binding follows: `string len $s` gives `["string",
    /// "length"]`, `::info ex x` gives `["info", "exists"]`. A default
    /// subcommand that no word names isn't part of it. Empty when the
    /// command word isn't a known literal.
    #[must_use]
    pub fn command_path(
        &self,
        dialect: Dialect,
        words: &[WordShape],
        binding: &Binding,
    ) -> Vec<String> {
        self.walk(dialect, words, binding)
            .map(|walk| walk.names)
            .unwrap_or_default()
    }

    /// Follows the `Subcommand` roles of `binding` from the command word.
    fn walk<'a>(
        &'a self,
        dialect: Dialect,
        words: &'a [WordShape],
        binding: &Binding,
    ) -> Option<Walk<'a>> {
        let command = words.first()?.value()?;
        let mut sig = self.lookup(dialect, command)?;
        let mut path = vec![command];
        let mut names = vec![sig.name.clone()];
        let mut abbreviated = Vec::new();
        for (i, role) in binding.roles.iter().enumerate().skip(1) {
            if *role != Role::Subcommand {
                continue;
            }
            let Some(text) = words.get(i).and_then(WordShape::value) else {
                break;
            };
            // The signature the word names, and the full name it names it by.
            let step: Option<(&CommandSig, String)> = match &sig.body {
                SigBody::Subcommands(subs) => {
                    match find_name(subs.iter().map(|s| (s.name.as_str(), s.exact)), text) {
                        Found::One(n) => Some((&subs[n], subs[n].name.clone())),
                        _ => None,
                    }
                }
                SigBody::Handler(Handler::After) => {
                    let found = find_name(AFTER_SUBCOMMANDS.iter().map(|&s| (s, false)), text);
                    let full = match found {
                        Found::One(n) => AFTER_SUBCOMMANDS[n],
                        _ => text,
                    };
                    if full != text {
                        abbreviated.push((i, full.to_string()));
                    }
                    // `after`'s subcommands have no signatures of their own.
                    path.push(text);
                    names.push(full.to_string());
                    continue;
                }
                SigBody::Handler(handler) => define_prefix(*handler).and_then(|prefix| {
                    let names = self.definition_names(prefix);
                    match find_name(names.iter().map(|n| (n.as_str(), false)), text) {
                        Found::One(n) => self
                            .get(&format!("{prefix}{}", names[n]))
                            .map(|next| (next, names[n].clone())),
                        _ => None,
                    }
                }),
                SigBody::Forms(_) => None,
            };
            let Some((next, full)) = step else {
                break;
            };
            if full != text {
                abbreviated.push((i, full.clone()));
            }
            path.push(text);
            names.push(full);
            sig = next;
        }
        Some(Walk {
            sig,
            path,
            abbreviated,
            names,
        })
    }

    /// The names of the definition commands under `prefix`, sorted.
    fn definition_names(&self, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .names()
            .filter_map(|n| n.strip_prefix(prefix))
            .map(str::to_string)
            .collect();
        names.sort();
        names
    }

    /// The subcommand names of `sig` that `word` is a (non-exact) prefix of.
    fn subcommand_candidates(&self, sig: &CommandSig, word: &str) -> Vec<String> {
        let all: Vec<(String, bool)> = match &sig.body {
            SigBody::Subcommands(subs) => subs.iter().map(|s| (s.name.clone(), s.exact)).collect(),
            SigBody::Handler(Handler::After) => AFTER_SUBCOMMANDS
                .iter()
                .map(|s| (s.to_string(), false))
                .collect(),
            SigBody::Handler(Handler::DictFilter) => DICT_FILTER_TYPES
                .iter()
                .map(|s| (s.to_string(), false))
                .collect(),
            SigBody::Handler(handler) => define_prefix(*handler)
                .map(|prefix| {
                    self.definition_names(prefix)
                        .into_iter()
                        .map(|n| (n, false))
                        .collect()
                })
                .unwrap_or_default(),
            SigBody::Forms(_) => Vec::new(),
        };
        all.into_iter()
            .filter(|(name, exact)| !exact && name.starts_with(word))
            .map(|(name, _)| name)
            .collect()
    }
}

/// The options of `sig` as sorted, deduplicated `(name, exact)` pairs: the
/// union over its forms, or `switch`'s list. `None` for other signatures.
fn option_names(sig: &CommandSig) -> Option<Vec<(String, bool)>> {
    let mut names: Vec<(String, bool)> = match &sig.body {
        SigBody::Forms(forms) => forms
            .iter()
            .flat_map(|f| f.options.iter().map(|o| (o.name.clone(), o.exact)))
            .collect(),
        SigBody::Handler(Handler::Switch) => SWITCH_OPTIONS
            .iter()
            .map(|(name, _)| (name.to_string(), false))
            .collect(),
        _ => return None,
    };
    names.sort();
    names.dedup_by(|a, b| a.0 == b.0);
    Some(names)
}

/// The full name `word` abbreviates: not itself a name, and a prefix of
/// exactly one non-exact name.
fn unique_prefix(names: &[(String, bool)], word: &str) -> Option<String> {
    if names.iter().any(|(name, _)| name == word) {
        return None;
    }
    match find_name(names.iter().map(|(n, exact)| (n.as_str(), *exact)), word) {
        Found::One(i) => Some(names[i].0.clone()),
        _ => None,
    }
}

/// `head: lead a, b, or c`, or just `head` when there are no names.
fn with_list(head: String, lead: &str, names: Vec<String>) -> String {
    if names.is_empty() {
        head
    } else {
        format!("{head}: {lead} {}", name_list(names, "or"))
    }
}

/// `a`, `a or b`, `a, b, or c`, sorted.
fn name_list(mut names: Vec<String>, conjunction: &str) -> String {
    names.sort();
    match names.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [a, b] => format!("{a} {conjunction} {b}"),
        [init @ .., last] => format!("{}, {conjunction} {last}", init.join(", ")),
    }
}
