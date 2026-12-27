//! The workspace host, package versions and the package index.
//!
//! Every version row was checked against tclsh 8.6.14 (`package vsatisfies`,
//! `package vcompare`).

mod common;

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use common::summary;
use plume_analysis::testing::{
    IfNeeded, Lookup, MemoryHost, PackageIndex, SourceTarget, vcompare, vsatisfies,
};
use plume_analysis::{BUNDLED_PACKAGES, KNOWN_PACKAGES, WorkspaceHost};
use proptest::prelude::*;

fn paths(list: &[&str]) -> Vec<PathBuf> {
    list.iter().map(PathBuf::from).collect()
}

#[test]
fn satisfies() {
    let rows: &[(&str, &str, bool)] = &[
        // A bare minimum means `min-(major+1)`.
        ("1.3", "1.2", true),
        ("2.0", "1.2", false),
        ("1.1", "1.2", false),
        ("1.2", "1.2", true),
        ("1.0", "1", true),
        ("1.9.9", "1", true),
        ("2", "1", false),
        // `min-` is open-ended.
        ("1.2", "1.2-", true),
        ("2.1", "1.2-", true),
        ("1.1", "1.2-", false),
        ("100.0", "1.2-", true),
        // `min-max` is min <= v < max.
        ("1.1", "1.2-2.0", false),
        ("1.5", "1.2-2.0", true),
        ("1.2", "1.2-2.0", true),
        ("2.0", "1.2-2.0", false),
        ("1.9.9", "1.2-2.0", true),
        ("1.5", "2.0-1.2", false),
        // `min == max` is exact.
        ("1.0", "1.0-1.0", true),
        ("1.0.0", "1.0-1.0", true),
        ("1.0.1", "1.0-1.0", false),
        ("1.0", "1-1.0.0", true),
        ("1.0a1", "1.0-1.0", false),
        ("1.0a1", "1.0a1-1.0a1", true),
        // Releases order above `a` and `b`, but a requirement's own bound
        // is a prefix: 1.0a1 satisfies `1.0` (tclsh) and `1.0-`, and is
        // below the maximum `1.0`, yet it doesn't satisfy `1.0.0`.
        ("1.0b2", "1.0-", true),
        ("1.0a1", "1.0", true),
        ("1.0a1", "1.0.0", false),
        ("1.0.0a1", "1.0.0", true),
        ("1.0a1", "1.0-1.0", false),
        ("1.0a1", "0.9-1.0", false),
        ("1.0a1", "0.9-1.0.0", true),
        ("1.0a1", "1.0b1", false),
        ("1.0b1", "1.0a1", true),
        ("1.0b2", "1.0b1-1.0b2", false),
        ("1.0b1", "1.0b1-1.0b2", true),
        ("1.1a1", "1.1", true),
        ("1.0", "1.0a1", true),
        // Numbers are compared as numbers, even past machine width.
        ("1.10", "1.9", true),
        ("01", "1", true),
        ("1.99999999999999999999", "1.99999999999999999998-", true),
        // Malformed versions and requirements never satisfy.
        ("x", "1.0", false),
        ("", "1.0", false),
        ("1.", "1.0", false),
        ("1..0", "1.0", false),
        ("1a", "1.0", false),
        ("1.0a1b2", "1.0", false),
        ("1.0", "", false),
        ("1.0", "-", false),
        ("1.0", "-2.0", false),
        ("1.0", "1--", false),
        ("1.0", "1-2-3", false),
        ("1.0", "1.0-2.", false),
        ("1.0", " 1.0", false),
        ("1.0", "x", false),
        ("1.0", "1.0a", false),
        ("1\u{661}", "1", false),
    ];
    for (version, requirement, expected) in rows {
        assert_eq!(
            vsatisfies(version, requirement),
            *expected,
            "vsatisfies({version:?}, {requirement:?})"
        );
    }
}

#[test]
fn compare() {
    let rows: &[(&str, &str, Ordering)] = &[
        ("1.10", "1.9", Ordering::Greater),
        ("1.0a1", "1.0", Ordering::Less),
        ("1.0a1", "1.0b2", Ordering::Less),
        ("1.0b2", "1.0", Ordering::Less),
        ("1.0a1", "1.0a2", Ordering::Less),
        ("1.0a1", "1.0.0", Ordering::Less),
        ("1.0", "1.0.0", Ordering::Equal),
        ("1", "1.0", Ordering::Equal),
        ("01", "1", Ordering::Equal),
        ("1.0.1", "1.0", Ordering::Greater),
        ("2.0a1", "1.9", Ordering::Greater),
        ("1.0a1.1", "1.0a1", Ordering::Greater),
        ("1.0", "1.0", Ordering::Equal),
        ("12345678901234567890", "9", Ordering::Greater),
    ];
    for (a, b, expected) in rows {
        assert_eq!(vcompare(a, b), *expected, "vcompare({a:?}, {b:?})");
        assert_eq!(vcompare(b, a), expected.reverse(), "vcompare({b:?}, {a:?})");
    }
    // A malformed version orders below every valid one; two of them by text.
    assert_eq!(vcompare("x", "0"), Ordering::Less);
    assert_eq!(vcompare("0", "x"), Ordering::Greater);
    assert_eq!(vcompare("a", "b"), Ordering::Less);
    assert_eq!(vcompare("x", "x"), Ordering::Equal);
}

proptest! {
    /// Versions and requirements of any text never panic, and `vcompare`
    /// is a consistent order.
    #[test]
    fn versions_never_panic(a in "[0-9ab.\\- x]{0,12}", b in "[0-9ab.\\- x]{0,12}", c in "[0-9ab.\\- x]{0,12}") {
        let _ = vsatisfies(&a, &b);
        prop_assert_eq!(vcompare(&a, &b), vcompare(&b, &a).reverse());
        if vcompare(&a, &b) != Ordering::Greater && vcompare(&b, &c) != Ordering::Greater {
            prop_assert_ne!(vcompare(&a, &c), Ordering::Greater);
        }
    }
}

/// An `IfNeeded` from the real text of a `pkgIndex.tcl` at `index`.
fn ifneeded(index: &str, text: &str) -> Vec<IfNeeded> {
    summary(index, text).ifneeded
}

fn sample_index() -> PackageIndex {
    let mut index = PackageIndex::default();
    let path = "/w/foo/pkgIndex.tcl";
    for entry in ifneeded(
        path,
        "package ifneeded foo 1.3 [list source [file join $dir foo.tcl]]",
    ) {
        index.add_ifneeded(Path::new(path), &entry);
    }
    index.add_module(Path::new("/ext/util/str-1.2.tm"), Path::new("/ext"));
    index
}

fn found_versions(lookup: &Lookup) -> Vec<String> {
    match lookup {
        Lookup::Found(entries) => entries.iter().map(|e| e.version.clone()).collect(),
        other => panic!("not found: {other:?}"),
    }
}

#[test]
fn lookup_finds_entries_and_checks_versions() {
    let index = sample_index();
    let Lookup::Found(entries) = index.lookup("foo", &[], false) else {
        panic!("foo not found");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "foo");
    assert_eq!(entries[0].version, "1.3");
    assert_eq!(entries[0].files, paths(&["/w/foo/foo.tcl"]));
    assert_eq!(entries[0].index, Path::new("/w/foo/pkgIndex.tcl"));
    assert!(!entries[0].opaque);

    let req = |r: &[&str]| r.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(
        index.lookup("foo", &req(&["2.0"]), false),
        Lookup::Version {
            found: vec!["1.3".to_owned()]
        }
    );
    assert!(matches!(
        index.lookup("foo", &req(&["1.0"]), false),
        Lookup::Found(_)
    ));
    // `-exact`.
    assert!(matches!(
        index.lookup("foo", &req(&["1.3"]), true),
        Lookup::Found(_)
    ));
    assert!(matches!(
        index.lookup("foo", &req(&["1.3.0"]), true),
        Lookup::Found(_)
    ));
    assert!(matches!(
        index.lookup("foo", &req(&["1.2"]), true),
        Lookup::Version { .. }
    ));
    // Several requirements: any one satisfies, as in Tcl.
    assert!(matches!(
        index.lookup("foo", &req(&["3.0", "1.0"]), false),
        Lookup::Found(_)
    ));
    assert!(matches!(
        index.lookup("foo", &req(&["3.0", "2.0"]), false),
        Lookup::Version { .. }
    ));
    // A requirement plume can't read is never satisfied.
    assert!(matches!(
        index.lookup("foo", &req(&["x"]), false),
        Lookup::Version { .. }
    ));
}

#[test]
fn lookup_modules() {
    let index = sample_index();
    for name in ["util::str", "str"] {
        let Lookup::Found(entries) = index.lookup(name, &[], false) else {
            panic!("{name} not found");
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].version, "1.2");
        assert_eq!(entries[0].files, paths(&["/ext/util/str-1.2.tm"]));
        assert!(!entries[0].opaque);
    }
    // Only suffixes of the directory path: `util` alone isn't a module.
    assert_eq!(index.lookup("util", &[], false), Lookup::Missing);
    assert!(matches!(
        index.lookup("str", &["1.0".to_owned()], false),
        Lookup::Found(_)
    ));
}

#[test]
fn module_names_and_roots() {
    let mut index = PackageIndex::default();
    let root = Path::new("/ext");
    index.add_module(Path::new("/ext/a/b/c/deep-2.0.tm"), root);
    index.add_module(Path::new("/ext/top-1.0.tm"), root);
    index.add_module(Path::new("/ext/my-lib-3.1a2.tm"), root);
    index.add_module(Path::new("/ext/a/noversion.tm"), root);
    index.add_module(Path::new("/ext/a/bad-x.tm"), root);
    index.add_module(Path::new("/ext/a/-1.0.tm"), root);
    // Outside the root: the file name alone.
    index.add_module(Path::new("/other/q/out-1.0.tm"), root);
    for name in [
        "deep",
        "c::deep",
        "b::c::deep",
        "a::b::c::deep",
        "top",
        "out",
    ] {
        assert!(
            matches!(index.lookup(name, &[], false), Lookup::Found(_)),
            "{name}"
        );
    }
    assert_eq!(index.lookup("b::deep", &[], false), Lookup::Missing);
    assert_eq!(index.lookup("q::out", &[], false), Lookup::Missing);
    let Lookup::Found(entries) = index.lookup("my-lib", &[], false) else {
        panic!("my-lib");
    };
    assert_eq!(entries[0].version, "3.1a2");
    assert_eq!(index.lookup("noversion", &[], false), Lookup::Missing);
    assert_eq!(index.lookup("bad", &[], false), Lookup::Missing);
    assert_eq!(index.lookup("", &[], false), Lookup::Missing);
}

#[test]
fn lookup_bundled_known_and_missing() {
    let index = sample_index();
    // Bundled: the version is ignored.
    assert_eq!(
        index.lookup("http", &["9".to_owned()], false),
        Lookup::Bundled
    );
    assert_eq!(index.lookup("msgcat", &[], true), Lookup::Bundled);
    for name in [
        "Thread",
        "tdbc::sqlite3",
        "tdbc",
        "Tk",
        "itcl",
        "Itcl",
        "sqlite3",
        "Ttrace",
    ] {
        assert_eq!(index.lookup(name, &[], false), Lookup::Known, "{name}");
    }
    assert_eq!(index.lookup("nosuch", &[], false), Lookup::Missing);
    assert_eq!(index.lookup("tdbcx", &[], false), Lookup::Missing);
    assert!(BUNDLED_PACKAGES.contains(&"http"));
    assert!(KNOWN_PACKAGES.contains(&"Thread"));
}

#[test]
fn bundled_names_win_over_index_entries() {
    let mut index = PackageIndex::default();
    index.add_module(Path::new("/ext/http-1.0.tm"), Path::new("/ext"));
    assert_eq!(index.lookup("http", &[], false), Lookup::Bundled);
}

#[test]
fn several_versions_are_all_found() {
    let mut index = PackageIndex::default();
    let a = "/w/a/pkgIndex.tcl";
    let b = "/w/b/pkgIndex.tcl";
    for (path, text) in [
        (
            a,
            "package ifneeded foo 1.3 [list source [file join $dir a.tcl]]",
        ),
        (
            b,
            "package ifneeded foo 1.5 [list source [file join $dir b.tcl]]",
        ),
    ] {
        for entry in ifneeded(path, text) {
            index.add_ifneeded(Path::new(path), &entry);
        }
    }
    let one = ["1.0".to_owned()];
    let lookup = index.lookup("foo", &one, false);
    assert_eq!(found_versions(&lookup), ["1.3", "1.5"]);
    let Lookup::Found(entries) = lookup else {
        unreachable!()
    };
    assert_eq!(entries[0].files, paths(&["/w/a/a.tcl"]));
    assert_eq!(entries[1].files, paths(&["/w/b/b.tcl"]));
    // Only the entries that satisfy.
    let lookup = index.lookup("foo", &["1.4".to_owned()], false);
    assert_eq!(found_versions(&lookup), ["1.5"]);
    // Versions in a miss are sorted and deduplicated.
    let miss = index.lookup("foo", &["2.0".to_owned()], false);
    assert_eq!(
        miss,
        Lookup::Version {
            found: vec!["1.3".to_owned(), "1.5".to_owned()]
        }
    );
}

#[test]
fn version_misses_are_sorted_and_deduplicated() {
    let mut index = PackageIndex::default();
    let path = "/w/p/pkgIndex.tcl";
    let text = "package ifneeded foo 1.10 {}\npackage ifneeded foo 1.9 {}\npackage ifneeded foo 1.9 {}\npackage ifneeded foo 1.0b1 {}";
    for entry in ifneeded(path, text) {
        index.add_ifneeded(Path::new(path), &entry);
    }
    assert_eq!(
        index.lookup("foo", &["3.0".to_owned()], false),
        Lookup::Version {
            found: ["1.0b1", "1.9", "1.10"].map(String::from).to_vec()
        }
    );
}

#[test]
fn ifneeded_entries_keep_sources_in_order_and_opacity() {
    let mut index = PackageIndex::default();
    let path = "/w/p/pkgIndex.tcl";
    let text = "package ifneeded two 1.0 \"source [file join $dir a.tcl]; source [file join $dir b.tcl]\"\npackage ifneeded lib 1.0 [list load [file join $dir lib.so]]\npackage ifneeded rel 1.0 {source x.tcl}";
    for entry in ifneeded(path, text) {
        index.add_ifneeded(Path::new(path), &entry);
    }
    let Lookup::Found(two) = index.lookup("two", &[], false) else {
        panic!("two");
    };
    assert_eq!(two[0].files, paths(&["/w/p/a.tcl", "/w/p/b.tcl"]));
    assert!(!two[0].opaque);
    let Lookup::Found(lib) = index.lookup("lib", &[], false) else {
        panic!("lib");
    };
    assert_eq!(lib[0].files, [] as [&Path; 0]);
    assert!(lib[0].opaque);
    let Lookup::Found(rel) = index.lookup("rel", &[], false) else {
        panic!("rel");
    };
    // A relative `source` is no path: the entry keeps no file for it, and
    // is opaque since the file it reads is unknown (the summary alone does
    // not mark this script opaque).
    assert_eq!(rel[0].files, [] as [&Path; 0]);
    assert!(rel[0].opaque);
    let relative = ifneeded(path, "package ifneeded rel 1.0 {source x.tcl}");
    assert!(!relative[0].opaque);
    assert!(matches!(
        relative[0].sources[..],
        [SourceTarget::Relative(_)]
    ));
    // A mix keeps its path files and is opaque.
    let mixed = "package ifneeded mix 1.0 \"source [file join $dir a.tcl]; source x.tcl\"";
    for entry in ifneeded(path, mixed) {
        index.add_ifneeded(Path::new(path), &entry);
    }
    let Lookup::Found(mix) = index.lookup("mix", &[], false) else {
        panic!("mix");
    };
    assert_eq!(mix[0].files, paths(&["/w/p/a.tcl"]));
    assert!(mix[0].opaque);
}

#[test]
fn memory_host_files_and_directories() {
    let mut host = MemoryHost::new(&[
        ("/w/a/x.tcl", "x"),
        ("/w/b.tcl", "y"),
        ("/w/a/y/z.tcl", "z"),
    ]);
    let list = |host: &mut MemoryHost, dir: &str| host.list_dir(Path::new(dir));
    assert_eq!(list(&mut host, "/w"), Some(paths(&["/w/a", "/w/b.tcl"])));
    assert_eq!(
        list(&mut host, "/w/a"),
        Some(paths(&["/w/a/x.tcl", "/w/a/y"]))
    );
    assert_eq!(list(&mut host, "/"), Some(paths(&["/w"])));
    assert_eq!(list(&mut host, "/w/b.tcl"), Some(Vec::new()));
    assert_eq!(list(&mut host, "/nosuch"), Some(Vec::new()));
    assert!(!host.is_file(Path::new("/w/a")));
    assert!(host.is_file(Path::new("/w/b.tcl")));
    assert!(!host.is_file(Path::new("/w/c.tcl")));
    assert_eq!(host.read(Path::new("/w/b.tcl")).as_deref(), Some("y"));
    assert_eq!(host.read(Path::new("/w/a")), None);
    assert_eq!(host.read(Path::new("/nosuch")), None);
    // An unreadable directory is listed in its parent, can't be listed
    // itself, and holds files that may exist but can't be read.
    let mut locked = host.clone().with_unreadable(&["/w/a", "/v/l"]);
    assert_eq!(list(&mut locked, "/w/a"), None);
    assert_eq!(list(&mut locked, "/w/a/y"), None);
    assert_eq!(list(&mut locked, "/v"), Some(paths(&["/v/l"])));
    assert!(!locked.is_file(Path::new("/w/a")));
    assert!(locked.is_file(Path::new("/w/a/x.tcl")));
    assert!(locked.is_file(Path::new("/v/l/any.tcl")));
    assert_eq!(locked.read(Path::new("/w/a/x.tcl")), None);
    assert_eq!(locked.read(Path::new("/w/b.tcl")).as_deref(), Some("y"));
    // Every `read` is recorded, in order, found or not.
    assert_eq!(host.reads(), paths(&["/w/b.tcl", "/w/a", "/nosuch"]));
}

#[test]
fn memory_host_registry_and_auto_path() {
    let mut host = MemoryHost::new(&[]);
    let registry = host.registry(Path::new("/w/a.tcl"));
    assert!(registry.get("puts").is_some());
    assert_eq!(host.default_auto_path(), [] as [&Path; 0]);
    assert_eq!(host.auto_path_calls(), 1);
    let mut host = MemoryHost::new(&[]).with_auto_path(&["/usr/lib/tcl8.6", "/opt/tcllib"]);
    assert_eq!(
        host.default_auto_path(),
        paths(&["/usr/lib/tcl8.6", "/opt/tcllib"])
    );
    host.default_auto_path();
    assert_eq!(host.auto_path_calls(), 2);
    // A custom registry replaces the bundled one.
    let custom = std::sync::Arc::new(plume_signatures::Registry::empty());
    let mut host = MemoryHost::new(&[]).with_registry(custom.clone());
    assert!(std::sync::Arc::ptr_eq(
        &host.registry(Path::new("/w/a.tcl")),
        &custom
    ));
}
