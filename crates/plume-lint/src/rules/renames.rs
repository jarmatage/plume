//! What the proc rules share: literal `rename`s of a command.

use plume_syntax::WordShape;
use std::ops::Range;

use plume_analysis::{Command, CommandId, FileModel, Target, qualify};

/// The qualified name of the command a literal `rename OLD …` renames. A
/// `rename` in a namespace plume can't know reads `OLD` as global.
pub(super) fn renamed_name(c: &Command) -> Option<String> {
    if c.target != Target::Signature
        || c.name.as_deref().map(|n| n.strip_prefix("::").unwrap_or(n)) != Some("rename")
    {
        return None;
    }
    let old = c.shapes.get(1).and_then(WordShape::value)?;
    let namespace = if c.namespace.is_empty() {
        "::"
    } else {
        &c.namespace
    };
    Some(qualify(namespace, old))
}

/// Whether one of the commands in `range` renames `qualified`.
pub(super) fn renamed_in(model: &FileModel, range: Range<CommandId>, qualified: &str) -> bool {
    model
        .commands
        .get(range)
        .unwrap_or_default()
        .iter()
        .any(|c| renamed_name(c).as_deref() == Some(qualified))
}
