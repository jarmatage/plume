//! Shared helpers for the plume-fmt integration tests.
//!
//! Each test binary compiles this module separately and uses only some of
//! the helpers, so unused ones must not trip `dead_code` under `-D warnings`.
#![allow(dead_code)]

use std::ops::Range;
use std::sync::LazyLock;

use plume_fmt::{FormatError, FormatOptions, Formatted, verify};
use plume_signatures::Registry;

/// The proptest strategy for arbitrary Tcl-ish source text: up to 300 units,
/// each a single char from the class or one of the multi-char openers `{*}`
/// and `${`. The class covers uppercase (the `\U` and hex `A-F` escape
/// paths), non-ASCII chars, `\v` and `\f`.
pub const TCL_SOURCE: &str =
    r#"(?:[ a-z0-9A-FUxé😀$\\\[\]{}"\;#\n\r\t\x0b\x0c()*:]|\{\*\}|\$\{){0,300}"#;

/// The bundled registry, built once per test binary.
pub static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::bundled);

/// The text that [`plume_fmt::format`] makes, not verified: the tests ask
/// [`verify::check`], or compare it.
pub fn format(
    text: &str,
    registry: &Registry,
    options: FormatOptions,
) -> Result<String, FormatError> {
    plume_fmt::format(text, registry, options).map(Formatted::unverified_for_tests)
}

/// [`format`] for [`plume_fmt::format_lines`].
pub fn format_lines(
    text: &str,
    registry: &Registry,
    options: FormatOptions,
    lines: Range<u32>,
) -> Result<String, FormatError> {
    plume_fmt::format_lines(text, registry, options, lines).map(Formatted::unverified_for_tests)
}

/// Assert that `input` formats to `expected`, and that `expected` is a
/// formatting of `input` by [`verify::check`].
#[track_caller]
pub fn check_fmt(input: &str, expected: &str) {
    assert_eq!(
        format(input, &REGISTRY, FormatOptions::default()).as_deref(),
        Ok(expected),
        "formatting {input:?}"
    );
    if let Err(v) = verify::check(input, expected, &REGISTRY, FormatOptions::default()) {
        panic!("formatting {input:?} to {expected:?}: {v}");
    }
}
