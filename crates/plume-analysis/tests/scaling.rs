//! Summarizing and completing take time about linear in the file: each input
//! is run at size n and at 4n, as `plume-lint/tests/scaling.rs` does with
//! linting.

mod common;

use std::fmt::Write;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use common::{REGISTRY, model, summary};
use plume_analysis::Navigation;
use plume_syntax::TextSize;

/// The growth from n to 4n at which an input fails.
const LIMIT: f64 = 8.0;

/// How often a pair of sizes is timed before it fails.
const TRIES: usize = 3;

/// Fails when `run(1)`, the input of size 4n, takes [`LIMIT`] times as long
/// as `run(0)`, the one of size `n`.
fn assert_growth(what: &str, mut run: impl FnMut(usize)) {
    // Loading the signatures would count against the first run.
    LazyLock::force(&REGISTRY);
    let mut least = [Duration::MAX; 2];
    let mut growth = f64::INFINITY;
    for _ in 0..TRIES {
        for (size, least) in least.iter_mut().enumerate() {
            let start = Instant::now();
            run(size);
            *least = (*least).min(start.elapsed());
        }
        growth = least[1].as_secs_f64() / least[0].as_secs_f64();
        eprintln!("{what}: {growth:.2} times from n to 4n, {least:?}");
        if growth < LIMIT {
            return;
        }
    }
    panic!("{what}: {growth:.2} times from n to 4n, {least:?}");
}

/// `n` top-level variables.
fn globals(n: usize) -> String {
    (0..n).fold(String::new(), |mut src, i| {
        writeln!(src, "set x{i} {i}").unwrap();
        src
    })
}

#[test]
fn summary_of_many_global_variables() {
    let sources = [globals(1_000), globals(4_000)];
    assert_growth("summary", |size| {
        std::hint::black_box(summary("/w/a.tcl", &sources[size]));
    });
}

#[test]
fn completion_of_a_variable_among_many() {
    let sources = [1_000, 4_000].map(|n| {
        let src = globals(n) + "puts $";
        (model(&src), TextSize::try_from(src.len()).unwrap())
    });
    assert_growth("completion", |size| {
        let (model, at) = &sources[size];
        let navigation = Navigation {
            model,
            registry: &REGISTRY,
            path: None,
            workspace: None,
        };
        let items = navigation.completions_at(*at, &[]).unwrap().items;
        assert!(items.len() >= [1_000, 4_000][size]);
    });
}

/// `n` each of procs and their calls, methods of one class and their `my`
/// calls, and braced words that may be scripts.
fn names(n: usize) -> String {
    let mut methods = String::new();
    let mut src = String::new();
    for i in 0..n {
        writeln!(src, "proc p{i} {{x}} {{puts $x}}\np{i} $::g{i}").unwrap();
        writeln!(src, "each_of v{i} {{set y $v{i}}}").unwrap();
        writeln!(methods, "method m{i} {{}} {{my m{i}}}").unwrap();
    }
    src + "oo::class create C {\n" + &methods + "}\n"
}

#[test]
fn tokens_of_many_names() {
    let sources = [500, 2_000].map(|n| model(&names(n)));
    assert_growth("tokens", |size| {
        let navigation = Navigation {
            model: &sources[size],
            registry: &REGISTRY,
            path: None,
            workspace: None,
        };
        assert!(navigation.tokens(None).len() >= [500, 2_000][size]);
    });
}
