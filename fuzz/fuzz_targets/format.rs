//! Valid UTF-8, as `plume format` takes it: `format` returns, and every
//! output passes the formatter's equivalence check.
#![no_main]

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use plume_fmt::{FormatOptions, format, verify};
use plume_signatures::Registry;

static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::bundled);

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    // At the default, few inputs of a fuzzer have a line to wrap.
    for line_length in [100, 40] {
        let options = FormatOptions { line_length };
        if let Ok(formatted) = format(text, &REGISTRY, options)
            && let output = formatted.unverified_for_tests()
            && let Err(violation) = verify::check(text, &output, &REGISTRY, options)
        {
            panic!("at {line_length}: {violation}");
        }
    }
});
