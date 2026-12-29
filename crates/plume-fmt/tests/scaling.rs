//! Wrapping time grows about linearly with the file, measured as in
//! `plume-lint/tests/scaling.rs`: each input is formatted at size n and at
//! 4n, and the second may not take [`LIMIT`] times as long as the first.

mod common;

use std::fmt::Write;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use common::{REGISTRY, format};
use plume_fmt::FormatOptions;

/// The growth from n to 4n at which an input fails.
const LIMIT: f64 = 8.0;

/// How often a pair of sizes is timed before it fails.
const TRIES: usize = 3;

/// Fails when formatting `input(4 * n)`, which has lines to wrap, takes
/// [`LIMIT`] times as long as formatting `input(n)`.
fn assert_linear(what: &str, n: usize, input: impl Fn(usize) -> String) {
    LazyLock::force(&REGISTRY);
    let sources = [input(n), input(4 * n)];
    let mut least = [Duration::MAX; 2];
    let mut growth = f64::INFINITY;
    for _ in 0..TRIES {
        for (source, least) in sources.iter().zip(&mut least) {
            let start = Instant::now();
            let out = format(source, &REGISTRY, FormatOptions::default()).unwrap();
            *least = (*least).min(start.elapsed());
            assert!(
                out.lines().count() > source.lines().count(),
                "{what}: not wrapped"
            );
        }
        growth = least[1].as_secs_f64() / least[0].as_secs_f64();
        eprintln!("{what}: {least:?}, {growth:.2} times from {n} to 4 x {n}");
        if growth < LIMIT {
            return;
        }
    }
    panic!("{what}: {growth:.2} times from {n} to 4 x {n}, {least:?}");
}

const LONG: &str = "[concat $a_list_of_things $another_list_of_things $more_things $x]";

#[test]
fn many_long_lines() {
    assert_linear("long commands", 500, |n| {
        let mut src = String::new();
        for i in 0..n {
            writeln!(src, "if {{$x{i}}} {{set y{i} [lsort -unique {LONG}]}}").unwrap();
        }
        src
    });
}

#[test]
fn one_long_line() {
    assert_linear("words of a command", 4_000, |n| {
        format!("list{}\n", " $element".repeat(n))
    });
    assert_linear("options of a command", 4_000, |n| {
        format!("cmd{}\n", " -option 1".repeat(n))
    });
    assert_linear("substitutions of a command", 400, |n| {
        format!("list{}\n", format!(" {LONG}").repeat(n))
    });
    assert_linear("arms of a switch", 1_000, |n| {
        format!("switch $x {{{}}}\n", " pattern {puts $x}".repeat(n))
    });
}

#[test]
fn one_command_over_many_long_lines() {
    let line = format!(" \\\n    {LONG} {LONG}");
    assert_linear("continued lines", 400, |n| {
        format!("list{}\n", line.repeat(n))
    });
}

#[test]
fn many_failed_expressions() {
    assert_linear("failed expressions", 400, |n| {
        format!("list {LONG} {LONG}\n{}", "expr {1 +}\n".repeat(n))
    });
}

#[test]
fn many_scripts_that_a_cancel_may_name() {
    assert_linear("scripts of after", 400, |n| {
        let mut src = format!("list {LONG} {LONG}\nafter cancel $x\n");
        for i in 0..n {
            writeln!(src, "after 1 {{puts  {i}}}").unwrap();
        }
        src
    });
}
