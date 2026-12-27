//! The names that words give as variables.

use plume_signatures::{ArgType, Level, Role, VarAccess, VarRef, level};
use plume_syntax::{
    SyntaxElement, SyntaxKind, SyntaxNode, TextRange, TextSize, WordShape, split_list,
};

use crate::model::{FileModel, Param, Target, VarEvent, VarEventKind, VarShape};
use crate::names::{is_identifier, qualified_name_parts, tail, var_name_parts};

/// How many frames up an `upvar` (or `uplevel`) with these words reaches,
/// [`u8::MAX`] for any number, and the index of its first word after the
/// level, as the binder reads it.
pub(super) fn frames_up(shapes: &[WordShape], upvar: bool) -> (u8, usize) {
    let named = shapes.get(1).and_then(WordShape::value);
    let n = shapes.len().saturating_sub(1);
    match (named, named.and_then(level)) {
        (_, Some(level)) => (frames(level), 2),
        (None, None) if (upvar && n % 2 == 1) || (!upvar && n >= 2) => (u8::MAX, 2),
        _ => (1, 1),
    }
}

/// The frames up a level reaches: 0 for `#0` (the global frame),
/// [`u8::MAX`] for other absolute levels, which may be any frame.
fn frames(level: Level) -> u8 {
    match level {
        Level::Absolute(0) => 0,
        Level::Absolute(_) => u8::MAX,
        Level::Relative(up) => u8::try_from(up).unwrap_or(u8::MAX),
    }
}

/// Whether a word is the value of one of `params` and nothing else: `$n`,
/// `${n}` or `{*}$n`.
pub(super) fn param_value(word: &SyntaxNode, params: &[Param]) -> bool {
    let text = word.text().to_string();
    let text = text.strip_prefix("{*}").unwrap_or(&text);
    let name = text
        .strip_prefix("${")
        .and_then(|t| t.strip_suffix('}'))
        .or_else(|| text.strip_prefix('$'));
    word.kind() == SyntaxKind::BARE_WORD
        && name.is_some_and(|n| is_identifier(n) && params.iter().any(|p| p.name == n))
}

/// Whether a call with these words has an argument whose value plume can't
/// read.
pub(crate) fn computes_argument(shapes: &[WordShape]) -> bool {
    shapes.iter().skip(1).any(|s| s.value().is_none())
}

/// Whether `array set`'s list word is a literal.
pub(super) fn list_is_literal(shapes: &[WordShape], roles: &[Role]) -> bool {
    let var = roles
        .iter()
        .position(|r| matches!(r, Role::Arg(ArgType::Var(_))));
    let list = var.and_then(|v| (v + 1..roles.len()).find(|&i| roles[i].is_data()));
    list.is_some_and(|i| shapes[i].literal.is_some())
}

/// Whether the command at `path` links its `Var` words.
pub(super) fn links(path: &[&str]) -> bool {
    matches!(
        path,
        ["global" | "variable" | "upvar", ..] | ["namespace", "upvar"]
    )
}

/// Whether a variable reference may create or change the variable.
pub(super) fn writes(r: VarRef) -> bool {
    match r.access {
        VarAccess::Write | VarAccess::ReadWrite => true,
        VarAccess::Name => r.creates,
        VarAccess::Read => false,
    }
}

/// What a variable-name word names.
pub(super) enum Named {
    /// A local variable, and whether the word names one of its elements.
    Local(String, bool),
    /// A namespace variable whose name starts with `::`, which it keeps, and
    /// whether the word names one of its elements.
    Qualified(String, bool),
    /// Another namespace variable, or no valid name.
    NotLocal,
    /// A name plume can't read.
    Dynamic,
}

/// What the `Var` word of the command at `path` names: its literal (`global
/// ::a::b` and `variable ::a::b` link the local `b`), or the literal base of
/// an element whose index is substituted (`a($i)`).
pub(super) fn var_name(path: &[&str], word: &SyntaxNode, shape: &WordShape) -> Named {
    let qualified_links = matches!(path.first(), Some(&("global" | "variable")));
    let Some(literal) = shape.literal.as_deref() else {
        if let Some(base) = keyed_base(word) {
            return Named::Local(base, true);
        }
        return match literal_tail(word).filter(|_| qualified_links) {
            Some(tail) => match var_name_parts(&tail) {
                Some((name, element)) => Named::Local(name, element),
                None => Named::NotLocal,
            },
            None => Named::Dynamic,
        };
    };
    let name = if qualified_links {
        tail(literal)
    } else {
        literal
    };
    if let Some((name, element)) = var_name_parts(name) {
        return Named::Local(name, element);
    }
    match qualified_name_parts(name) {
        Some((name, element)) => Named::Qualified(name, element),
        None => Named::NotLocal,
    }
}

/// The base of a bare or quoted word written `name(index)` whose `name` is a
/// literal identifier (its index may hold substitutions): Tcl reads the
/// variable as an element of `name`, whatever the index becomes.
pub(crate) fn keyed_base(word: &SyntaxNode) -> Option<String> {
    let text = word.text().to_string();
    let text = match word.kind() {
        SyntaxKind::BARE_WORD => text.as_str(),
        SyntaxKind::QUOTED_WORD => text.strip_prefix('"')?.strip_suffix('"')?,
        _ => return None,
    };
    let (base, _) = text.split_once('(')?;
    (text.ends_with(')') && is_identifier(base)).then(|| base.to_owned())
}

/// The literal tail of a bare or quoted word whose namespace is substituted
/// (`[namespace parent]::outData`, `${ns}::x`): what follows its last `::`,
/// when no substitution does. Tcl takes the tail after the last `::`
/// whatever the substitutions become.
fn literal_tail(word: &SyntaxNode) -> Option<String> {
    if !matches!(word.kind(), SyntaxKind::BARE_WORD | SyntaxKind::QUOTED_WORD) {
        return None;
    }
    let last = word
        .children_with_tokens()
        .filter(|e| e.kind() != SyntaxKind::QUOTE)
        .last()?;
    let text = last.into_token()?;
    if text.kind() != SyntaxKind::TEXT {
        return None;
    }
    let (_, tail) = text.text().rsplit_once("::")?;
    (!tail.is_empty()).then(|| tail.to_owned())
}

/// The literal of a word that may name a variable as a bare word does: a
/// bare word, a quoted word without substitutions, or a braced word, not
/// expanded.
pub(super) fn name_literal<'s>(word: &SyntaxNode, shape: &'s WordShape) -> Option<&'s str> {
    if shape.expanded || !is_word(word.kind()) {
        return None;
    }
    shape.literal.as_deref()
}

/// The variable a word may name for a command plume can't see into: the
/// base of a [`name_literal`] or of a bare or quoted keyed element, if it's
/// an identifier.
pub(super) fn bare_var_name(word: &SyntaxNode, shape: &WordShape) -> Option<String> {
    if shape.expanded {
        return None;
    }
    let name = match name_literal(word, shape) {
        Some(literal) => var_name_parts(literal)?.0,
        None => keyed_base(word)?,
    };
    is_identifier(&name).then_some(name)
}

/// [`list_names`] without the namespace variables.
pub(crate) fn var_list_names(word: &SyntaxNode, literal: &str) -> Vec<(String, bool, TextRange)> {
    let mut names = list_names(word, literal);
    names.retain(|(name, ..)| !name.starts_with("::"));
    names
}

/// The variables a `VarList` word with literal `literal` names: the first
/// field of each element, whether it's an array element, and where the
/// element is (the whole word when the tree doesn't show it).
pub(super) fn list_names(word: &SyntaxNode, literal: &str) -> Vec<(String, bool, TextRange)> {
    let Some(items) = split_list(literal) else {
        return Vec::new();
    };
    let elements: Option<Vec<SyntaxNode>> = word
        .children()
        .find(|n| n.kind() == SyntaxKind::LIST)
        .map(|l| l.children().filter(|n| is_word(n.kind())).collect())
        .filter(|e: &Vec<SyntaxNode>| e.len() == items.len());
    let mut out = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let Some(first) = split_list(item).and_then(|f| f.into_iter().next()) else {
            continue;
        };
        let Some((name, element)) = var_name_parts(&first).or_else(|| qualified_name_parts(&first))
        else {
            continue;
        };
        let range = elements
            .as_ref()
            .map_or_else(|| word.text_range(), |e| e[k].text_range());
        out.push((name, element, range));
    }
    out
}

pub(super) fn is_word(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::BARE_WORD | SyntaxKind::BRACED_WORD | SyntaxKind::QUOTED_WORD
    )
}

/// The variable a `VAR_SUBST` reads, and whether it's an array element.
/// Of the namespace variables only those whose name starts with `::`, which it
/// keeps.
pub(super) fn subst_name(node: &SyntaxNode) -> Option<(String, bool)> {
    let name = node
        .children_with_tokens()
        .filter_map(SyntaxElement::into_token)
        .find(|t| t.kind() == SyntaxKind::VAR_NAME)?;
    let name = name.text();
    let (base, element) = var_name_parts(name).or_else(|| qualified_name_parts(name))?;
    let indexed = node.children().any(|n| n.kind() == SyntaxKind::ARRAY_INDEX);
    Some((base, element || indexed))
}

/// Whether a node sits in an expression or list the parser built inside
/// `word`, rather than directly in the word's substitutions.
pub(super) fn in_structure(node: &SyntaxNode, word: &SyntaxNode) -> bool {
    node.ancestors().take_while(|a| a != word).any(|a| {
        matches!(
            a.kind(),
            SyntaxKind::EXPR | SyntaxKind::LIST | SyntaxKind::ARM_LIST
        )
    })
}

/// The base names of the `$name` and `${name}` substitutions in braced
/// text that starts at `start`, with their ranges. Namespace variables are
/// left out.
pub(super) fn braced_names(text: &str, start: TextSize) -> Vec<(String, TextRange)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'$' {
            i += 1;
            continue;
        }
        let from = i;
        let (name, end) = if bytes.get(i + 1) == Some(&b'{') {
            match text[i + 2..].find('}') {
                Some(close) => (&text[i + 2..i + 2 + close], i + 3 + close),
                None => break,
            }
        } else {
            let mut j = i + 1;
            while j < bytes.len() {
                let b = bytes[j];
                if b.is_ascii_alphanumeric() || b == b'_' {
                    j += 1;
                } else if b == b':' && bytes.get(j + 1) == Some(&b':') {
                    j += 2;
                } else {
                    break;
                }
            }
            (&text[i + 1..j], j)
        };
        i = end.max(from + 1);
        if let Some((base, _)) = var_name_parts(name) {
            let range = TextRange::new(start + text_size(from), start + text_size(end));
            out.push((base, range));
        }
    }
    out
}

/// For each command, whether it sits in a script that is data passed to a
/// command plume didn't bind (one the parser still read as a script).
pub(super) fn data_commands(model: &FileModel) -> Vec<bool> {
    let mut data = vec![false; model.commands.len()];
    for (id, c) in model.commands.iter().enumerate() {
        let Some(script) = c.node.parent() else {
            continue;
        };
        let via_subst = script
            .parent()
            .is_some_and(|p| p.kind() == SyntaxKind::CMD_SUBST);
        let Some(enclosing) = script
            .ancestors()
            .find(|a| a.kind() == SyntaxKind::COMMAND)
            .and_then(|n| model.command_at(&n))
        else {
            continue;
        };
        data[id] = data[enclosing]
            || (!via_subst && model.commands[enclosing].target != Target::Signature);
    }
    data
}

/// An event of a command in a data script: whatever may set a variable
/// possibly does, and everything else only mentions it.
pub(super) fn as_data(event: &mut VarEvent) {
    event.kind = match event.kind {
        VarEventKind::Write { .. } | VarEventKind::Link | VarEventKind::PossibleWrite => {
            VarEventKind::PossibleWrite
        }
        _ => VarEventKind::Mention,
    };
    event.shape = VarShape::Neutral;
    event.definite = true;
    event.guessed = true;
}

/// `n` as a text size, saturating: `n` is an offset into the text of one
/// token, which rowan already holds within `u32`.
fn text_size(n: usize) -> TextSize {
    TextSize::from(u32::try_from(n).unwrap_or(u32::MAX))
}
