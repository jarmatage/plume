//! A file summary that is written out as JSON and read again is the same
//! summary: `plume check` keeps them on disk that way.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::{TCL_SOURCE, summary, token_soup};
use plume_analysis::FileSummary;
use proptest::prelude::*;

/// The summary of `src`, which reads the same after it was stored.
fn assert_reloads_equal(path: &str, src: &str) -> FileSummary {
    let made = summary(path, src);
    let stored = serde_json::to_string(&made).unwrap();
    // A cache file has a summary in one line, after a tab.
    assert!(!stored.contains(['\n', '\t']), "{stored}");
    let reloaded: FileSummary = serde_json::from_str(&stored).unwrap();
    assert_eq!(reloaded, made, "{src:?}");
    made
}

/// A text that fills every field of a summary.
const EVERYTHING: &str = r#"
# Doc with a	tab, a \ and an é.
proc ns::f {a {b "x y"} args} {upvar 1 $a v; g $b; $obj run; tailcall h 1; source x.tcl}
proc if {} {}
proc computed $params {}
oo::class create C {
    superclass Base
    variable x y
    constructor {a} {uplevel 1 {set z 1}}
    method m {p {q 1}} {my n; $p go; tailcall k}
    method n {} {upvar 2 a b}
}
oo::class create D [list $body]
C create obj
set o [C new]
$o m 1
oo::objdefine obj {method own {} {}}
oo::objdefine $o {method own {} {}}
$cmd R variable x
namespace eval ns {
    namespace export f g*
    namespace import ::other::*
    namespace import -force ::other::puts
    namespace path {::a ::b}
    namespace export $computed
    namespace path $computed
    namespace import $computed
    variable v 1
}
package provide p 1.0
package provide q $version
package require -exact r 1.2
catch {package require s}
package ifneeded t 1.0 [list source [file join $dir t.tcl]]
if {$c} {package ifneeded u 1.0 [load $x]}
source [file join [file dirname [info script]] b.tcl]
source relative.tcl
source $computed
source /abs/c.tcl
lappend auto_path /opt [file dirname [info script]]
lappend auto_path $dir
rename puts _puts
interp alias {} al {} target
interp create child
namespace ensemble configure string -map {}
coroutine co f
eval $script
load lib.so
set ::g 1
set top $undefined
proc unknown args {}
trace add execution f enter t
"#;

/// What [`EVERYTHING`] has none of, since it may retype any object.
const TYPED: &str = "\
oo::class create C {method m {} {}}
set o [C new]
$o m
proc p {} {set c [C new]; $c m}
lappend auto_path $computed
";

#[test]
fn every_kind_of_fact_reloads() {
    // The names of the fields that no text fills.
    let mut empty: Option<BTreeSet<String>> = None;
    for text in [EVERYTHING, TYPED] {
        let made = assert_reloads_equal("/w/pkgIndex.tcl", text);
        let fields = serde_json::to_value(made).unwrap();
        let here = fields
            .as_object()
            .unwrap()
            .iter()
            .filter(|(_, value)| ["[]", "{}", "false"].contains(&value.to_string().as_str()))
            .map(|(name, _)| name.clone())
            .collect();
        empty = Some(match empty {
            Some(before) => before.intersection(&here).cloned().collect(),
            None => here,
        });
    }
    assert_eq!(empty, Some(BTreeSet::new()));
}

/// Every Tcl file under `dir`.
fn tcl_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            tcl_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "tcl" || e == "tm") {
            found.push(path);
        }
    }
}

#[test]
fn every_fixture_reloads() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for tests in ["plume-fmt", "plume-lint", "plume-syntax", "plume"] {
        tcl_files(&crates.join(tests).join("tests"), &mut files);
    }
    assert!(files.len() > 30, "{files:?}");
    for file in files {
        let text = String::from_utf8_lossy(&fs::read(&file).unwrap()).replace("\r\n", "\n");
        assert_reloads_equal(file.to_str().unwrap(), &text);
    }
}

proptest! {
    #[test]
    fn any_text_reloads(src in TCL_SOURCE) {
        assert_reloads_equal("/w/a.tcl", &src);
    }

    #[test]
    fn any_soup_reloads(src in token_soup()) {
        assert_reloads_equal("/w/a.tcl", &src);
    }
}
