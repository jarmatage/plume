//! `switch` arm lists: the braced `{pattern body …}` form, laid out like a
//! body whose items are the list's elements.

use plume_syntax::SyntaxNode;

use crate::printer::Printer;
use crate::script::{self, BODY_MAX_NEWLINES, Items};

/// Print the `ARM_LIST` `arms`, whose `{` was printed at `opener_level`, up
/// to (not including) its `}`.
///
/// The elements are copied by [`script::element`], so only the arm bodies
/// (nested scripts) inside them change. Elements on one line are separated
/// by one space, or by ` \` and a newline if a continuation separated them;
/// a line's first element goes at `opener_level + 1`. As in a body, a
/// one-line arm list has no padding, blank lines are capped at one and
/// dropped at the start and end, and the closer goes on its own line at
/// `opener_level` if the source had a `\n` before it. A continuation right
/// after the opener or right before the closer keeps its line break, and a
/// list without elements stays blank, as in a body.
pub(crate) fn arm_list(p: &mut Printer, arms: &SyntaxNode, opener_level: usize) {
    let tail = script::items(
        p,
        arms,
        Items::Arms,
        opener_level + 1,
        BODY_MAX_NEWLINES,
        true,
    );
    if let Some(tail) = tail {
        script::close_line(p, tail, opener_level);
    } else {
        script::blank(p, arms, opener_level);
    }
}
