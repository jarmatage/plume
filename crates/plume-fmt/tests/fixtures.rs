//! Real-code fixtures: each `tests/data/NAME.tcl` formats to the snapshot
//! `tests/data/NAME.out.tcl` (regenerate with `UPDATE_EXPECT=1`), and passes
//! `check_fmt`'s formatting check (`plume_fmt::verify::check`).

mod common;

use std::fs;
use std::path::Path;

use common::{REGISTRY, check_fmt, format};
use plume_fmt::FormatOptions;

#[test]
fn fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut inputs: Vec<_> = fs::read_dir(&dir)
        .expect("read tests/data")
        .map(|entry| entry.expect("read tests/data entry").path())
        .filter(|path| {
            path.extension().is_some_and(|e| e == "tcl")
                && !path.to_string_lossy().ends_with(".out.tcl")
        })
        .collect();
    inputs.sort();
    assert!(!inputs.is_empty(), "no fixtures in {}", dir.display());
    for input in inputs {
        let text = fs::read_to_string(&input).expect("read fixture");
        let formatted = format(&text, &REGISTRY, FormatOptions::default())
            .unwrap_or_else(|e| panic!("{}: refused: {e}", input.display()));
        expect_test::expect_file![input.with_extension("out.tcl")].assert_eq(&formatted);
        check_fmt(&text, &formatted);
    }
}
