//! Any bytes, decoded as `plume check` decodes them: the parse gives the text
//! back byte for byte, and reading it as a list and placing its errors return.
#![no_main]

use std::hint::black_box;
use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use plume_analysis::parse_source;
use plume_signatures::Registry;
use plume_syntax::{LineIndex, split_list};

static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::bundled);

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let parsed = parse_source(&text, &REGISTRY).parse;
    assert_eq!(parsed.syntax_node().to_string(), text.as_ref());
    black_box(split_list(&text));
    let index = LineIndex::new(&text);
    for error in parsed.errors() {
        for offset in [error.range.start(), error.range.end()] {
            black_box((index.line_col(offset), index.line_col_utf16(offset)));
        }
    }
});
