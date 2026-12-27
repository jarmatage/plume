//! `syntax-error`: script and list syntax errors the parser found.

use plume_syntax::SyntaxErrorKind;

use crate::context::Ctx;

const RULE: &str = super::SYNTAX_ERROR;

pub(crate) fn run(cx: &mut Ctx) {
    let parse = &cx.parsed.parse;
    for e in parse.errors() {
        if matches!(e.kind, SyntaxErrorKind::Script | SyntaxErrorKind::List) {
            cx.report(RULE, e.range, e.message.clone(), None);
        }
    }
}
