//! `line-length`: lines longer than the configured limit. Lines with a URL
//! are exempt: a URL can't be wrapped.

use plume_syntax::{TextRange, TextSize};

use crate::context::Ctx;

const RULE: &str = "line-length";

pub(crate) fn run(cx: &mut Ctx) {
    let limit = cx.options.line_length;
    let mut start = 0;
    for line in cx.text.split('\n') {
        let line_start = start;
        start += line.len() + 1;
        let n = line.chars().count();
        if n <= limit || line.contains("://") {
            continue;
        }
        let past = line
            .char_indices()
            .nth(limit)
            .map_or(line.len(), |(i, _)| i);
        let range = TextRange::new(size(line_start + past), size(line_start + line.len()));
        cx.report(
            RULE,
            range,
            format!("line is {n} characters long (limit {limit})"),
            None,
        );
    }
}

fn size(n: usize) -> TextSize {
    TextSize::from(u32::try_from(n).unwrap_or(u32::MAX))
}
