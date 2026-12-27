//! What the call around a position takes: the signature an editor shows
//! while the call is typed, with the parameter the cursor is on.

use std::ops::Range;

use plume_syntax::{SyntaxKind, SyntaxNode, TextSize, command_words, split_list, word_shape};

use crate::complete::{innermost_script, only_blanks};
use crate::model::Param;
use crate::navigate::{Facts, Navigation, Referent};

/// The signature of the call a position is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureHelp {
    /// The line of the synopsis that fits the words typed, or the usage of a
    /// proc, method or constructor, as `wrong-args` prints it.
    pub label: String,
    /// The bytes of `label` that are the parameter at the position, when it
    /// is one the signature names.
    pub active: Option<Range<usize>>,
    /// The proc's doc comment, or the summary of a command.
    pub doc: Option<String>,
}

/// `prefix` and then `params` as Tcl lists them in `wrong # args`, with the
/// bytes each parameter takes.
#[must_use]
pub fn usage_text(prefix: &str, params: &[Param]) -> (String, Vec<Range<usize>>) {
    let mut usage = prefix.to_owned();
    let mut at = Vec::new();
    for (i, param) in params.iter().enumerate() {
        usage.push(' ');
        let start = usage.len();
        if param.default.is_some() {
            // `{args 5}` takes the rest too, but Tcl doesn't say so.
            usage.push('?');
            usage.push_str(&param.name);
            usage.push('?');
        } else if i + 1 == params.len() && param.name == "args" {
            usage.push_str("?arg ...?");
        } else {
            usage.push_str(&param.name);
        }
        at.push(start..usage.len());
    }
    (usage, at)
}

/// The parameters of a list as [`Referent`]s give it (`a {b 1} args`).
fn params_of(list: &str) -> Vec<Param> {
    split_list(list)
        .into_iter()
        .flatten()
        .map(|element| {
            let mut fields = split_list(&element).unwrap_or_default().into_iter();
            Param {
                name: fields.next().unwrap_or_default(),
                default: fields.next(),
                range: plume_syntax::TextRange::default(),
            }
        })
        .collect()
}

/// A usage with the parameter the argument `k` (from 0) is bound to marked:
/// Tcl binds them in order, and a final `args` takes the rest.
fn of_params(
    prefix: &str,
    params: Option<&str>,
    k: Option<usize>,
) -> (String, Option<Range<usize>>) {
    let Some(params) = params.map(params_of) else {
        return (prefix.to_owned(), None);
    };
    let (label, at) = usage_text(prefix, &params);
    let rest = params.last().is_some_and(|p| p.name == "args");
    let active = k
        .map(|k| if rest { k.min(params.len() - 1) } else { k })
        .and_then(|k| at.get(k).cloned());
    (label, active)
}

impl Navigation<'_> {
    /// The signature of the innermost command whose own words hold
    /// `offset`: `None` between the commands of a body, in the command word
    /// and for a command plume knows nothing of.
    #[must_use]
    pub fn signature_at(&self, offset: TextSize) -> Option<SignatureHelp> {
        self.reading(offset, |read| read.signature_in(offset))
    }

    /// [`Navigation::signature_at`], by this model.
    fn signature_in(&self, offset: TextSize) -> Option<SignatureHelp> {
        let tree = self.tree_at(offset);
        let local = offset.checked_sub(tree.shift)?;
        let text = tree.root.text().to_string();
        let script = innermost_script(&tree.root, local);
        let command = holding(&script, &text, local)?;
        let words = command_words(&command);
        let at = words
            .iter()
            .position(|w| w.text_range().start() <= local && local <= w.text_range().end())
            .unwrap_or_else(|| {
                words
                    .iter()
                    .filter(|w| w.text_range().end() <= local)
                    .count()
            });
        if at == 0 {
            return None;
        }
        let ctx = self.command_ctx(&tree, &command);
        let id = tree
            .holder
            .is_none()
            .then(|| self.model.command_at(&command))
            .flatten();
        let facts = self.facts_now();
        if let Some(id) = id
            && let Some(help) = self.method_signature(&facts, id, &words, at)
        {
            return Some(help);
        }
        let shapes: Vec<_> = words.iter().map(word_shape).collect();
        let name = shapes.first()?.value()?;
        if let Some(Referent::Procs(procs)) = self.call(&facts, &ctx.namespace, name, id) {
            let proc = procs.first()?;
            let (label, active) = of_params(name, proc.params.as_deref(), Some(at - 1));
            return Some(SignatureHelp {
                label,
                active,
                doc: proc.doc.clone(),
            });
        }
        let Some(usage) = self.registry.usage(ctx.dialect, &shapes, at) else {
            // The command may be text rather than a call: a braced
            // argument of a proc, which plume reads as a script.
            return self.proc_around(&facts, tree.holder?, offset);
        };
        Some(SignatureHelp {
            label: usage.lines.get(usage.active_line)?.clone(),
            active: usage.active,
            doc: usage.summary,
        })
    }

    /// The signature of the proc that command `id` calls, at its word that
    /// holds `offset`.
    fn proc_around(&self, facts: &Facts<'_>, id: usize, offset: TextSize) -> Option<SignatureHelp> {
        let c = self.model.commands.get(id)?;
        let at = c
            .words
            .iter()
            .position(|w| w.text_range().contains_inclusive(offset))?;
        let name = c.shapes.first()?.value()?;
        let Referent::Procs(procs) = self.call(facts, &c.namespace, name, Some(id))? else {
            return None;
        };
        let proc = procs.first()?;
        let (label, active) = of_params(name, proc.params.as_deref(), Some(at.checked_sub(1)?));
        Some(SignatureHelp {
            label,
            active,
            doc: proc.doc.clone(),
        })
    }

    /// The signature of the method or constructor that command `id` runs.
    fn method_signature(
        &self,
        facts: &Facts<'_>,
        id: usize,
        words: &[SyntaxNode],
        at: usize,
    ) -> Option<SignatureHelp> {
        let c = self.model.commands.get(id)?;
        let (referent, args_from) = if let Some(next) = self.chain_word(facts, c, 0) {
            let nextto = c.name.as_deref().is_some_and(|n| n.ends_with("nextto"));
            (next, if nextto { 2 } else { 1 })
        } else {
            let word = words.get(1)?;
            // The name of a definition is being written, not called.
            if self.method_definition(word.text_range()).is_some() {
                return None;
            }
            let method = self.method_word(facts, id, 1, word.text_range())?;
            let constructs = words.get(1).is_some_and(|w| w.text() == "create")
                && matches!(&method, Referent::Methods(m) if m.first().is_some_and(|m| m.member.name == "constructor"));
            (method, if constructs { 3 } else { 2 })
        };
        let Referent::Methods(methods) = referent else {
            return None;
        };
        let target = methods.first()?;
        let prefix = words
            .iter()
            .take(args_from)
            .map(|w| w.text().to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let (label, active) = of_params(
            &prefix,
            target.member.params.as_deref(),
            at.checked_sub(args_from),
        );
        Some(SignatureHelp {
            label,
            active,
            doc: target.doc.clone(),
        })
    }
}

/// The command of `script` whose words hold `local`, blanks after the last
/// one included.
fn holding(script: &SyntaxNode, text: &str, local: TextSize) -> Option<SyntaxNode> {
    let mut before = None;
    for element in script.children_with_tokens() {
        let range = element.text_range();
        match element.kind() {
            SyntaxKind::COMMENT if range.start() < local && local <= range.end() => return None,
            SyntaxKind::COMMAND => {
                if range.contains_inclusive(local) {
                    return element.into_node();
                }
                if range.end() <= local {
                    before = element.into_node();
                }
            }
            _ => {}
        }
    }
    before.filter(|c| {
        text.get(usize::from(c.text_range().end())..usize::from(local))
            .is_some_and(only_blanks)
    })
}
