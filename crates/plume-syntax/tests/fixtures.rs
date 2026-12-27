//! Fixture corpus: every `tests/data/*.tcl` is parsed with `TestClassifier`
//! and compared with its `.txt` expected tree (`expect_test`).

mod common;

use std::fmt::Write;
use std::fs;
use std::path::PathBuf;

use common::TestClassifier;
use expect_test::expect_file;
use plume_syntax::{NullClassifier, parse};

fn fixtures() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .expect("tests/data exists")
        .map(|e| e.expect("readable dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "tcl"))
        .collect();
    files.sort();
    files
}

fn read(path: &PathBuf) -> String {
    String::from_utf8(fs::read(path).expect("readable fixture")).expect("fixture is UTF-8")
}

#[test]
fn fixture_trees() {
    let files = fixtures();
    assert!(!files.is_empty(), "no fixtures found");
    for path in files {
        let src = read(&path);
        let parsed = parse(&src, &TestClassifier);
        let node = parsed.syntax_node();
        assert_eq!(node.to_string(), src, "not lossless: {}", path.display());

        let mut out = format!("{node:#?}");
        out.push_str("errors:\n");
        for e in parsed.errors() {
            writeln!(
                out,
                "{:?} {}..{} {}",
                e.kind,
                u32::from(e.range.start()),
                u32::from(e.range.end()),
                e.message
            )
            .unwrap();
        }
        expect_file![path.with_extension("txt")].assert_eq(&out);
    }
}

/// `plume check` runs with `NullClassifier` over this directory, so every
/// fixture except `errors_recovery.tcl` must parse without errors.
#[test]
fn fixtures_are_clean_with_null_classifier() {
    for path in fixtures() {
        let src = read(&path);
        let parsed = parse(&src, &NullClassifier);
        assert_eq!(parsed.syntax_node().to_string(), src);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == "errors_recovery.tcl" {
            assert!(!parsed.errors().is_empty(), "{name} should have errors");
        } else {
            assert!(parsed.errors().is_empty(), "{name}: {:?}", parsed.errors());
        }
    }
}
