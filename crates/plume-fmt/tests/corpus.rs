//! Tcl's own library sources (`tests/corpus`, copied unedited from Tcl
//! 8.6.14) must parse without a single error and format cleanly.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use common::{REGISTRY, format};
use plume_fmt::FormatOptions;
use plume_fmt::verify::check;
use plume_syntax::{LineIndex, SyntaxKind, TextSize, parse};

/// Every `.tcl` and `.tm` file under `tests/corpus`, sorted, with its text.
fn corpus() -> Vec<(PathBuf, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).expect("readable corpus dir") {
            let path = entry.expect("readable dir entry").path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "tcl" || e == "tm") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus"),
        &mut files,
    );
    files.sort();
    assert_eq!(files.len(), 15, "corpus files: {files:?}");
    files
        .into_iter()
        .map(|p| {
            let text = String::from_utf8(fs::read(&p).expect("readable corpus file"))
                .expect("corpus file is UTF-8");
            (p, text)
        })
        .collect()
}

#[test]
fn corpus_parses_clean() {
    let mut problems = Vec::new();
    for (path, text) in corpus() {
        let parsed = parse(&text, &*REGISTRY);
        let index = LineIndex::new(&text);
        for e in parsed.errors() {
            let pos = index.line_col(e.range.start());
            problems.push(format!(
                "{}:{}:{}: {:?} {}",
                path.display(),
                pos.line + 1,
                pos.col + 1,
                e.kind,
                e.message
            ));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn corpus_formats() {
    // One thread for each file: the biggest takes most of the time.
    thread::scope(|scope| {
        for (path, text) in corpus() {
            scope.spawn(move || {
                for line_length in [100, 40] {
                    let options = FormatOptions { line_length };
                    let out = match format(&text, &REGISTRY, options) {
                        Ok(out) => out,
                        Err(e) => panic!("{}: {e}", path.display()),
                    };
                    if let Err(v) = check(&text, &out, &REGISTRY, options) {
                        panic!("{} at {line_length}: {v}", path.display());
                    }
                }
            });
        }
    });
}

/// What is still too long is a comment, holds a URL, or has a string or
/// braced data at the limit.
#[test]
fn corpus_lines_that_stay_long() {
    let options = FormatOptions::default();
    let limit = options.line_length;
    let mut long = 0;
    for (path, text) in corpus() {
        let out = format(&text, &REGISTRY, options).unwrap();
        let root = parse(&out, &*REGISTRY).syntax_node();
        let mut start = 0;
        for line in out.split('\n') {
            let (at, line_start) = (line.char_indices().nth(limit), start);
            start += line.len() + 1;
            let Some((at, _)) = at else { continue };
            if line.contains("://") {
                continue;
            }
            long += 1;
            let offset = TextSize::try_from(line_start + at).unwrap();
            let token = root.token_at_offset(offset).right_biased().unwrap();
            let data = token.kind() == SyntaxKind::COMMENT
                || token.parent_ancestors().any(|n| match n.kind() {
                    SyntaxKind::QUOTED_WORD => true,
                    SyntaxKind::BRACED_WORD => !n.children().any(|c| {
                        matches!(
                            c.kind(),
                            SyntaxKind::SCRIPT | SyntaxKind::EXPR | SyntaxKind::ARM_LIST
                        )
                    }),
                    _ => false,
                });
            assert!(data, "{}: {line}", path.display());
        }
    }
    assert!(long > 0, "nothing was looked at");
}
