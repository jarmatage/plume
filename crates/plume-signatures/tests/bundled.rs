//! The bundled signature data: coverage of the Tcl 8.6 command list, and
//! how the core built-ins, the ensembles, `TclOO`, the bundled packages and
//! the math commands bind.

mod common;

use common::{b, bd};
use plume_signatures::{Registry, SigBody};
use plume_syntax::{Dialect, SyntaxKind, parse};

/// `scripts/tcl86-commands.tcl`'s output: `<group> <command path>` lines.
const COMMANDS: &str = include_str!("data/tcl86-commands.txt");

/// Asserts that every command path of `group` in the Tcl 8.6 command list
/// resolves in `Registry::bundled()`: the command by `get`, then each
/// subcommand word by exact name.
///
/// Resolution stops at a `SigBody::Handler`: a handler owns the rest of
/// the words, so the remaining subcommand words count as resolved (`after`
/// is a handler, and the list has `ensembles after cancel` etc.).
fn assert_group_complete(group: &str) {
    let reg = Registry::bundled();
    let mut lines = 0;
    let mut missing = Vec::new();
    for line in COMMANDS.lines() {
        let mut words = line.split(' ');
        if words.next() != Some(group) {
            continue;
        }
        lines += 1;
        let path: Vec<&str> = words.collect();
        if !resolves(&reg, &path) {
            missing.push(path.join(" "));
        }
    }
    assert!(lines > 0, "no lines in group {group:?}");
    assert!(
        missing.is_empty(),
        "{} of {lines} {group} paths don't resolve:\n  {}",
        missing.len(),
        missing.join("\n  ")
    );
}

fn resolves(reg: &Registry, path: &[&str]) -> bool {
    let Some((name, subs)) = path.split_first() else {
        return false;
    };
    let Some(mut sig) = reg.get(name) else {
        return false;
    };
    for word in subs {
        match &sig.body {
            SigBody::Handler(_) => return true,
            SigBody::Subcommands(children) => match children.iter().find(|c| c.name == *word) {
                Some(child) => sig = child,
                None => return false,
            },
            SigBody::Forms(_) => return false,
        }
    }
    true
}

#[test]
fn core_complete() {
    assert_group_complete("core");
}

#[test]
fn core_table() {
    let reg = Registry::bundled();
    let table: &[(&str, &str)] = &[
        (r"set x", "cmd var:r"),
        (r"set x 1", "cmd var:w+ value"),
        (r"proc p {a} {b}", "cmd value params script:proc"),
        (r"while {$i} {b}", "cmd expr script"),
        (
            r"for {set i 0} {$i < 3} {incr i} {b}",
            "cmd script expr script script",
        ),
        (r"expr {$a}", "cmd expr"),
        (r"expr $a + 1", "cmd value value value"),
        (r"catch {a} r o", "cmd script var:w+ var:w+"),
        (r"eval {a}", "cmd script"),
        (r"eval a b", "cmd value value"),
        (r"apply {{x} {b}} 1", "cmd lambda value"),
        (r"incr i 2", "cmd var:rw+ int"),
        (r"lset l 0 x", "cmd var:rw indexes value"),
        (r"global a b", "cmd var:n+ var:n+"),
        (
            r"regexp -nocase -- {a} $s m",
            "cmd opt -- regexp value var:w+",
        ),
        (r"puts -nonewline", "cmd value"),
        (r"puts -nonewline stdout x", "cmd opt value value"),
        (r"time {a} 10", "cmd script int"),
        // Vendor shells add options to `source`, so none is checked.
        (r"source -encoding utf-8 f.tcl", "cmd value value value"),
        (r"source -echo -verbose f.tcl", "cmd value value value"),
        (r"source -enc utf-8 f.tcl", "cmd value value value"),
        (r"source f.tcl", "cmd value"),
        (r"vwait done", "cmd var:n"),
        (r"gets $f line", "cmd value var:w+"),
        (r"unset -nocomplain -- a b", "cmd opt -- var:n var:n"),
        (
            r"lsort -index 1 -decreasing $l",
            "cmd opt optval:indexes opt sortlist",
        ),
        (r"lsearch -exact $l -1", "cmd opt value value"),
        (
            r"fileevent $f readable {a}",
            "cmd value choice script:global",
        ),
        (r"exec -ignorestderr -- ls -l", "cmd opt -- value value"),
        (
            r"return -code error x",
            "cmd returnopts returnopts returnopts",
        ),
        (r"if {$x} {a}", "cmd expr script"),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

const CORE_VALID_CALLS: &[&str] = &[
    r"append v a b",
    r"append v",
    r"apply {{x} {set x}} 1",
    r"auto_execok ls",
    r"auto_load nosuchcmd ::",
    r"auto_qualify a ::",
    r"auto_import nosuch*",
    r"catch {error x} r o",
    r"catch {set a}",
    r"cd .",
    r"close $f",
    r"close $p w",
    r"concat",
    r"concat a b",
    r"error m",
    r"error m i c",
    r"eval {set y 1}",
    r"eval set y 1",
    r"exec -keepnewline -- true",
    r"exec true",
    r"expr {1+2}",
    r"expr 1 + 2",
    r"fconfigure stdout",
    r"fconfigure stdout -buffering",
    r"fconfigure stdout -buffering full -translation auto",
    r"fcopy $f $g -size 10 -command cb",
    r"fileevent stdin readable",
    r"fileevent stdin readable {}",
    r"for {set i 0} {$i < 1} {incr i} {}",
    r"format %d 1",
    r"gets stdin",
    r"gets stdin line",
    r"glob -nocomplain *",
    r"glob -nocomplain -directory /tmp -types d -- *",
    r"glob -nocomplain",
    r"global g1 g2",
    r"incr n",
    r"incr n 2",
    r"join {a b} ,",
    r"lappend L a b",
    r"lassign {1 2} x y",
    r"lindex {a b} 0",
    r"lindex {a b}",
    r"linsert {a} 0 b c",
    r"list",
    r"llength {a}",
    r"lrange {a b} 0 end",
    r"lrepeat 2 a",
    r"lreplace {a b} 0 0",
    r"lreverse {a b}",
    r"lsearch -exact -all -inline {a b} a",
    r"lsearch -index 0 -start 1 {{a} {b}} b",
    r"lsearch {a b} -1",
    r"lset L 0 z",
    r"lset L z",
    r"lsort -index 0 -decreasing -unique {{a} {b}}",
    r"lsort -stride 2 {a 1 b 2}",
    r"lsort -command {string compare} {b a}",
    r"lsort -index",
    r"open /dev/null",
    r"open /dev/null r",
    r"open /dev/null {RDONLY} 0644",
    r"parray arr",
    r"pid",
    r"pid $p",
    r"proc pp {a {b 1} args} {return}",
    r"puts -nonewline stdout {}",
    r"puts stdout {} nonewline",
    r"puts -foo x",
    r"read -nonewline stdin",
    r"read stdin 1",
    r"read stdin nonewline",
    r"regexp -nocase -- {a} abc m",
    r"regexp -all -inline a abc",
    r"regexp {(a)(b)} ab m s1 s2",
    r"regexp -about {a+}",
    r"regexp -about a b c",
    r"regexp -start 1 a abc",
    r"regsub -all a abc b",
    r"regsub a abc b out",
    r"rename pp pq",
    r"return -code ok -level 0 x",
    r"return",
    r"scan {1 2} {%d %d} s1 s2",
    r"seek $f 0 start",
    r"set x",
    r"set x 1",
    r"socket -server cb -myaddr 127.0.0.1 0",
    r"socket -myaddr 127.0.0.1 -async 127.0.0.1 1",
    r"source -encoding utf-8 /nonexistent",
    r"source /nonexistent",
    r"split a,b ,",
    r"subst -nocommands -novariables {$a}",
    r"tell $f",
    r"throw {A B} msg",
    r"time {set x 1} 2",
    r"timerate -direct {set x 1} 10",
    r"timerate {set x 1} 10 5",
    r"timerate -bogus 1",
    r"unknown",
    r"unset -nocomplain -- a b",
    r"unset -nocomplain",
    r"unset -foo",
    r"unset x",
    r"update",
    r"update idletasks",
    r"while 0 {}",
    r"case x in a {} default {}",
    r"case x {a {} b {}}",
    r"coroutine co apply {{} {yield 1}}",
    r"load -global -- /nonexistent",
    r"unload -nocomplain -- /nonexistent",
    r"pkg_mkIndex -lazy -load x* -- /nonexistent *.tcl",
    r"tcl_endOfWord abc 0",
    r"tcl_startOfNextWord abc 0",
    r"tcl_startOfPreviousWord abc 2",
    r"tcl_wordBreakAfter abc 0",
    r"tcl_wordBreakBefore abc 2",
    r"tcl_findLibrary nosuch 1.0 1.0.0 {} NOSUCH_LIBRARY nosuch_library",
    r"tailcall set x",
    r"yield",
    r"yieldto set x",
    r"vwait done",
    r"exit 0",
];

/// Calls that tclsh 8.6.14 accepts (no "wrong # args" or option error;
/// runtime errors such as a missing file are fine). None may bind with an
/// error: a signature that rejects working code is a false positive.
#[test]
fn core_accepts_valid_calls() {
    let reg = Registry::bundled();
    for src in CORE_VALID_CALLS {
        let got = b(&reg, src);
        assert!(
            got != "unknown" && !got.contains(" | "),
            "src: {src}\n got: {got}"
        );
    }
}

/// Calls that tclsh 8.6.14 rejects with "wrong # args" or a bad option.
#[test]
fn core_rejects_invalid_calls() {
    let reg = Registry::bundled();
    let table: &[(&str, &str)] = &[
        (r"set a b c", "cmd ? ? ? | wrong-args@2"),
        (r"incr", "cmd | wrong-args@-"),
        (r"lsort -bogus $l", "cmd ? ? | unknown-option@1"),
        (r"regexp -nocase", "cmd ? | wrong-args@-"),
        (r"lset x", "cmd ? | wrong-args@-"),
        (r"exec -bogus ls", "cmd ? ? | unknown-option@1"),
        (r"lsearch a", "cmd ? | wrong-args@-"),
        (
            r"puts -nonewline stdout x extra",
            "cmd ? ? ? ? | wrong-args@4",
        ),
        (r"proc p {a}", "cmd ? ? | wrong-args@-"),
        (r"catch {a} r o x", "cmd ? ? ? ? | wrong-args@4"),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

#[test]
fn ensembles_complete() {
    assert_group_complete("ensembles");
}

#[test]
fn ensembles_table() {
    let reg = Registry::bundled();
    let table: &[(&str, &str)] = &[
        (r"string length $s", "cmd sub value"),
        (r"string len $s", "cmd sub value"),
        (r"string is integer -strict $x", "cmd sub choice opt value"),
        (r"dict for {k v} $d {b}", "cmd sub varlist:w+ dict script"),
        (r"dict with d k {b}", "cmd sub var:rw value script"),
        (r"dict set d k v", "cmd sub var:rw+ value value"),
        (r"namespace eval ns {b}", "cmd sub value script:namespace"),
        (r"namespace eval ns a b", "cmd sub value value value"),
        (r"array set a $l", "cmd sub var:w+ even"),
        (r"info exists x", "cmd sub var:n"),
        (r"package require -exact Tcl 8.6", "cmd sub opt pkg pkgver"),
        (r"package require http", "cmd sub pkg"),
        (r"package provide foo 1.0", "cmd sub pkg pkgver"),
        (
            r"package ifneeded foo 1.0 {b}",
            "cmd sub pkg pkgver script:global",
        ),
        (r"interp eval $i {b}", "cmd sub value script:global"),
        (
            r"chan event $f readable {b}",
            "cmd sub value choice script:global",
        ),
        (
            r"clock format $t -format %Y",
            "cmd sub int opt optval:value",
        ),
        (r"binary scan $d a* v", "cmd sub value value var:w+"),
        (r"string bogus x", "cmd ? ? | unknown-subcommand@1"),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

const ENSEMBLE_VALID_CALLS: &[&str] = &[
    r"array anymore a [array startsearch a]",
    r"array donesearch a [array startsearch a]",
    r"array exists a",
    r"array get a",
    r"array get a k*",
    r"array names a",
    r"array names a k*",
    r"array names a -glob k*",
    r"array names a -regexp",
    r"array nextelement a [array startsearch a]",
    r"array set a {k2 v2}",
    r"array size a",
    r"array startsearch a",
    r"array statistics a",
    r"array unset a",
    r"array unset a k*",
    r"binary decode base64 YWJj",
    r"binary decode base64 -strict YWJj",
    r"binary decode hex -strict 616263",
    r"binary decode uuencode {#86)C}",
    r"binary encode base64 abc",
    r"binary encode base64 -maxlen 10 -wrapchar x abc",
    r"binary encode base64 -maxlen",
    r"binary encode hex abc",
    r"binary encode uuencode -maxlen 10 abc",
    r"binary format a3 abc",
    r"binary format a*a* a b",
    r"binary scan abc a* v",
    r"binary scan abc a1a1 v1 v2",
    r"binary e hex abc",
    r"chan blocked $f",
    r"chan close $f",
    r"chan configure $f",
    r"chan configure $f -blocking",
    r"chan configure $f -blocking 0 -buffering line",
    r"chan copy $f $g",
    r"chan copy $f $g -size 1 -command list",
    r"chan eof $f",
    r"chan event $f readable",
    r"chan event $f readable {}",
    r"chan event $f readable {puts hi}",
    r"chan flush $g",
    r"chan gets $f",
    r"chan gets $f v",
    r"chan names",
    r"chan names std*",
    r"chan pending input $f",
    r"chan pipe",
    r"chan pop $f",
    r"chan puts x",
    r"chan puts $g x",
    r"chan puts -nonewline $g x",
    r"chan puts -nonewline x",
    r"chan puts $g x nonewline",
    r"chan read $f",
    r"chan read -nonewline $f",
    r"chan read $f 10",
    r"chan read $f nonewline",
    r"chan seek $f 0",
    r"chan seek $f 0 start",
    r"chan tell $f",
    r"chan conf $f",
    r"clock add $t",
    r"clock add $t 1 day",
    r"clock add $t 1 day -gmt 1",
    r"clock add $t -gmt 1 1 day",
    r"clock add $t -1 day",
    r"clock add $t 1 day 2 hours -timezone :UTC -locale C",
    r"clock clicks",
    r"clock clicks -milliseconds",
    r"clock clicks -micro",
    r"clock format $t",
    r"clock format $t -format %Y -gmt 1 -locale C",
    r"clock format $t -f %Y",
    r"clock microseconds",
    r"clock milliseconds",
    r"clock scan 2020-01-01 -format %Y-%m-%d -base 0 -gmt 1 -locale C",
    r"clock scan now",
    r"clock seconds",
    r"clock sec",
    r"dict append d k x y",
    r"dict append d k",
    r"dict create",
    r"dict create a b c d",
    r"dict exists $d k",
    r"dict exists $d k k2",
    r"dict filter $d key k*",
    r"dict filter $d value v*",
    r"dict filter $d script {k v} {expr 1}",
    r"dict for {k v} $d {}",
    r"dict get $d",
    r"dict get $d k",
    r"dict incr n k",
    r"dict incr n k 5",
    r"dict info $d",
    r"dict keys $d",
    r"dict keys $d k*",
    r"dict lappend d k a b",
    r"dict map {k v} $d {set v}",
    r"dict merge",
    r"dict merge $d $d",
    r"dict remove $d",
    r"dict remove $d k k2",
    r"dict replace $d",
    r"dict replace $d k v2",
    r"dict set d k v",
    r"dict set dd k1 k2 v",
    r"dict size $d",
    r"dict unset d k",
    r"dict unset dd k1 k2",
    r"dict update d k vv {set vv}",
    r"dict values $d",
    r"dict values $d v*",
    r"dict with d {}",
    r"dict with dd k1 {}",
    r"dict w d {}",
    r"encoding convertfrom abc",
    r"encoding convertfrom utf-8 abc",
    r"encoding convertto abc",
    r"encoding convertto utf-8 abc",
    r"encoding dirs",
    r"encoding names",
    r"encoding system",
    r"encoding system utf-8",
    r"file atime /tmp",
    r"file attributes /tmp",
    r"file attributes /tmp -permissions",
    r"file channels",
    r"file channels std*",
    r"file copy -force -- /nonexistent/a /nonexistent/b",
    r"file copy /nonexistent/a /nonexistent/b /nonexistent/c",
    r"file delete",
    r"file delete -force",
    r"file delete -force -- /nonexistent/-x",
    r"file delete /nonexistent/a /nonexistent/b",
    r"file dirname /a/b",
    r"file executable /tmp",
    r"file exists /tmp",
    r"file extension a.tcl",
    r"file isdirectory /tmp",
    r"file isfile /tmp",
    r"file join a",
    r"file join a b c",
    r"file link /tmp",
    r"file link -foo /nonexistent/b",
    r"file link -symbolic /nonexistent/x /tmp",
    r"file lstat /tmp sv",
    r"file mkdir",
    r"file mtime /tmp",
    r"file nativename /tmp",
    r"file normalize a",
    r"file owned /tmp",
    r"file pathtype a",
    r"file readable /tmp",
    r"file rename -force -- /nonexistent/a /nonexistent/b",
    r"file rootname a.tcl",
    r"file separator",
    r"file separator /tmp",
    r"file size /dev/null",
    r"file split /a/b",
    r"file stat /tmp sv",
    r"file system /tmp",
    r"file tail /a/b",
    r"file tempfile",
    r"file tempfile tv",
    r"file tempfile tv /tmp/plumeXXXX",
    r"file type /tmp",
    r"file volumes",
    r"file writable /tmp",
    r"file isd /tmp",
    r"history add {set x 1}",
    r"history add {set x 1} exec",
    r"history change x",
    r"history change x 1",
    r"history clear",
    r"history event",
    r"history event -1",
    r"history info",
    r"history info 5",
    r"history keep",
    r"history keep 10",
    r"history nextid",
    r"history redo 1",
    r"info args p",
    r"info body p",
    r"info class call C m",
    r"info class constructor C",
    r"info class definition C m",
    r"info class destructor C",
    r"info class filters C",
    r"info class forward C m",
    r"info class instances C",
    r"info class instances C *",
    r"info class methods C",
    r"info class methods C -all -private",
    r"info class methods C -a",
    r"info class methodtype C m",
    r"info class mixins C",
    r"info class subclasses C",
    r"info class subclasses C *",
    r"info class superclasses C",
    r"info class variables C",
    r"info cmdcount",
    r"info commands",
    r"info commands s*",
    r"info complete {set x}",
    r"info coroutine",
    r"info default p b dv",
    r"info errorstack",
    r"info errorstack {}",
    r"info exists x",
    r"info frame",
    r"info frame 0",
    r"info functions",
    r"info functions s*",
    r"info globals",
    r"info globals x*",
    r"info hostname",
    r"info level",
    r"info level 0",
    r"info library",
    r"info loaded",
    r"info loaded {}",
    r"info locals",
    r"info locals x*",
    r"info nameofexecutable",
    r"info object call o m",
    r"info object class o",
    r"info object class o C",
    r"info object definition o m",
    r"info object filters o",
    r"info object forward o m",
    r"info object isa class C",
    r"info object isa metaclass C",
    r"info object isa mixin o C",
    r"info object isa object o",
    r"info object isa typeof o C",
    r"info object isa c o",
    r"info object methods o",
    r"info object methods o -all -private",
    r"info object methodtype o m",
    r"info object mixins o",
    r"info object namespace o",
    r"info object variables o",
    r"info object vars o",
    r"info object vars o *",
    r"info patchlevel",
    r"info procs",
    r"info procs p*",
    r"info script",
    r"info script x",
    r"info sharedlibextension",
    r"info tclversion",
    r"info vars",
    r"info vars x*",
    r"info cl superclasses C",
    r"info o class o",
    r"info ex x",
    r"interp alias {} foo",
    r"interp alias {} foo {}",
    r"interp alias {} foo {} list a b",
    r"interp aliases",
    r"interp aliases {}",
    r"interp bgerror {}",
    r"interp bgerror {} list",
    r"interp cancel",
    r"interp cancel -unwind -- {} r",
    r"interp children",
    r"interp children {}",
    r"interp create",
    r"interp create -safe -- x",
    r"interp create x",
    r"interp debug {}",
    r"interp debug {} -frame",
    r"interp debug {} -frame 1",
    r"interp delete",
    r"interp delete $i",
    r"interp eval {} {set x}",
    r"interp eval {} set x 2",
    r"interp exists foo",
    r"interp expose {} foo",
    r"interp expose {} foo bar",
    r"interp hidden",
    r"interp hidden {}",
    r"interp hide {} set",
    r"interp hide {} set hset",
    r"interp invokehidden {} -global -- set x",
    r"interp invokehidden {} -namespace ns -global set x 1",
    r"interp invokehidden {} set x",
    r"interp issafe",
    r"interp issafe {}",
    r"interp limit $i commands",
    r"interp limit $i commands -value",
    r"interp limit $i commands -value 100 -granularity 1",
    r"interp marktrusted {}",
    r"interp recursionlimit {}",
    r"interp recursionlimit {} 100",
    r"interp share {} stdin $i",
    r"interp slaves",
    r"interp target {} foo",
    r"interp transfer {} $f $i",
    r"interp ev {} {set x}",
    r"namespace children",
    r"namespace children ::",
    r"namespace children :: *",
    r"namespace code {set x}",
    r"namespace current",
    r"namespace delete",
    r"namespace delete ns",
    r"namespace ensemble configure string",
    r"namespace ensemble configure string -map",
    r"namespace ensemble configure string -prefixes 1",
    r"namespace ensemble create",
    r"namespace ensemble create -command ::foo -map {} -prefixes 0 -subcommands {} -parameters {} -unknown {}",
    r"namespace ensemble create -c ::foo",
    r"namespace ensemble exists string",
    r"namespace ensemble e string",
    r"namespace eval ns {}",
    r"namespace eval ns set x 1",
    r"namespace exists ns",
    r"namespace export",
    r"namespace export -clear",
    r"namespace export -clear a b",
    r"namespace export a b",
    r"namespace export -foo",
    r"namespace forget",
    r"namespace forget ns::*",
    r"namespace import",
    r"namespace import -force",
    r"namespace import -force ns::*",
    r"namespace import ns::*",
    r"namespace inscope ns {set v}",
    r"namespace inscope ns list a b",
    r"namespace origin set",
    r"namespace parent",
    r"namespace parent ::ns",
    r"namespace path",
    r"namespace path {}",
    r"namespace qualifiers a::b",
    r"namespace tail a::b",
    r"namespace unknown",
    r"namespace unknown {}",
    r"namespace upvar ns",
    r"namespace upvar ns v lv",
    r"namespace upvar ns v lv v lw",
    r"namespace upvar ns v l1 v l2 v l3",
    r"namespace upvar ns v l1 v l2 v l3 v l4",
    r"namespace upvar ns v l1 v l2 v l3 v l4 v l5",
    r"namespace which set",
    r"namespace which -command set",
    r"namespace which -variable x",
    r"namespace which -c set",
    r"namespace which -command",
    r"namespace cu",
    r"package forget",
    r"package forget a b",
    r"package ifneeded foo 1.0",
    r"package ifneeded foo 1.0 {}",
    r"package names",
    r"package prefer",
    r"package prefer latest",
    r"package present Tcl",
    r"package present Tcl 8.5 8.6",
    r"package present -exact Tcl 8.6.14",
    r"package provide foo",
    r"package provide foo 1.0",
    r"package require Tcl",
    r"package require Tcl 8.5",
    r"package require Tcl 8.5 8.6-",
    r"package require -exact Tcl 8.6.14",
    r"package require -foo",
    r"package require -foo 1",
    r"package require -ex 1",
    r"package unknown",
    r"package unknown {}",
    r"package vcompare 1 2",
    r"package versions Tcl",
    r"package vsatisfies 1 1 2-",
    r"package req Tcl",
    r"string bytelength abc",
    r"string cat",
    r"string cat a b",
    r"string compare a b",
    r"string compare -nocase -length 2 ab ac",
    r"string compare -n a b",
    r"string equal a b",
    r"string equal -nocase -length 1 a b",
    r"string first a abc",
    r"string first a abc 1",
    r"string index abc 0",
    r"string is integer 1",
    r"string is integer -strict 1",
    r"string is integer -strict -failindex fi 12x",
    r"string is int 1",
    r"string is integer -1",
    r"string is integer -strict -1",
    r"string last a abc",
    r"string last a abc 1",
    r"string length abc",
    r"string map {a b} abc",
    r"string map -nocase {a b} abc",
    r"string match a* abc",
    r"string match -nocase A* abc",
    r"string range abc 0 1",
    r"string repeat a 3",
    r"string replace abc 0 1",
    r"string replace abc 0 1 x",
    r"string reverse abc",
    r"string tolower ABC",
    r"string tolower ABC 0 1",
    r"string totitle abc",
    r"string toupper abc 0",
    r"string trim abc",
    r"string trim abc a",
    r"string trimleft abc a",
    r"string trimright abc c",
    r"string wordend abc 0",
    r"string wordstart abc 2",
    r"string length -abc",
    r"string first -a -abc",
    r"string equal -a -a",
    r"string compare -nocase -a -b",
    r"tcl::prefix all {apple banana} a",
    r"tcl::prefix longest {apple banana} a",
    r"tcl::prefix match {apple banana} a",
    r"tcl::prefix match -exact -message fruit -error {} {apple banana} a",
    r"tcl::prefix m {apple} a",
    r"::tcl::prefix match {apple banana} a",
    r"tcl::tm::add",
    r"tcl::tm::add /nonexistent2",
    r"tcl::tm::list",
    r"tcl::tm::path add",
    r"tcl::tm::path add /nonexistent1",
    r"tcl::tm::path list",
    r"tcl::tm::path remove /nonexistent1",
    r"tcl::tm::remove",
    r"tcl::tm::remove /nonexistent2",
    r"tcl::tm::roots /nonexistent3",
    r"trace add command p rename list",
    r"trace add execution p enter list",
    r"trace add variable x write list",
    r"trace add variable x {read write unset array} list",
    r"trace add v x write list",
    r"trace info command p",
    r"trace info execution p",
    r"trace info variable x",
    r"trace remove command p rename list",
    r"trace remove execution p enter list",
    r"trace remove variable x write list",
    r"trace variable x w list",
    r"trace vdelete x w list",
    r"trace vinfo x",
    r"trace a variable x write list",
    r"zlib adler32 abc",
    r"zlib adler32 abc 1",
    r"zlib compress abc",
    r"zlib compress abc 9",
    r"zlib crc32 abc",
    r"zlib crc32 abc 5",
    r"zlib decompress $bin",
    r"zlib decompress $bin 100",
    r"zlib deflate abc",
    r"zlib deflate abc 9",
    r"zlib gunzip $gz",
    r"zlib gunzip $gz -headerVar hv",
    r"zlib gunzip $gz -buffersize 100",
    r"zlib gzip abc",
    r"zlib gzip abc -level 9 -header {comment x}",
    r"zlib inflate [zlib deflate abc]",
    r"zlib inflate [zlib deflate abc] 100",
    r"zlib push gzip $g",
    r"zlib push gzip $g -level 9 -header {}",
    r"zlib push deflate $g -dictionary abc",
    r"zlib push inflate $f -limit 1",
    r"zlib stream compress",
    r"zlib stream compress -dictionary abc -level 9",
    r"zlib stream decompress -dictionary abc",
    r"zlib stream deflate -level 9",
    r"zlib stream gunzip",
    r"zlib stream gzip -level 9 -header {}",
    r"zlib stream inflate",
    r"zlib stream gz -l 9",
];

/// Ensemble calls that tclsh 8.6.14 accepts (no "wrong # args" or option
/// error; runtime errors such as a missing file are fine). None may bind
/// with an error: a signature that rejects working code is a false
/// positive.
#[test]
fn ensembles_accept_valid_calls() {
    let reg = Registry::bundled();
    for src in ENSEMBLE_VALID_CALLS {
        let got = b(&reg, src);
        assert!(
            got != "unknown" && !got.contains(" | "),
            "src: {src}\n got: {got}"
        );
    }
}

const ENSEMBLE_INVALID_CALLS: &[(&str, &str)] = &[
    (r"history foo", "cmd ? | unknown-subcommand@1"),
    (r"array set a", "cmd sub ? | wrong-args@-"),
    (r"array get a k extra", "cmd sub ? ? ? | wrong-args@4"),
    (r"array st a", "cmd ? ? | ambiguous-subcommand@1"),
    (r"dict with d", "cmd sub ? | wrong-args@-"),
    (r"dict exists d", "cmd sub ? | wrong-args@-"),
    (r"dict for {k v} $d", "cmd sub ? ? | wrong-args@-"),
    (
        r"string is integer -bogus 1",
        "cmd sub ? ? ? | unknown-option@3",
    ),
    (r"string is integer", "cmd sub ? | wrong-args@-"),
    (
        r"string compare -foo a b",
        "cmd sub ? ? ? | unknown-option@2",
    ),
    (
        r"string first a abc 0 extra",
        "cmd sub ? ? ? ? | wrong-args@5",
    ),
    (r"string range abc 0", "cmd sub ? ? | wrong-args@-"),
    (r"file stat /tmp", "cmd sub ? | wrong-args@-"),
    (
        r"file copy -x /nonexistent/a /nonexistent/b",
        "cmd sub ? ? ? | unknown-option@2",
    ),
    (r"file delete -x", "cmd sub ? | unknown-option@2"),
    (r"file volumes x", "cmd sub ? | wrong-args@2"),
    (r"file link -foo a b", "cmd sub ? ? ? | unknown-option@2"),
    (r"file e /tmp", "cmd ? ? | ambiguous-subcommand@1"),
    (r"encoding names x", "cmd sub ? | wrong-args@2"),
    (r"binary scan abc", "cmd sub ? | wrong-args@-"),
    (
        r"binary encode base64 -foo 1 abc",
        "cmd sub sub ? ? ? | unknown-option@3",
    ),
    (
        r"binary encode hex -maxlen 1 abc",
        "cmd sub sub ? ? ? | wrong-args@4",
    ),
    (
        r"binary decode base64 a b",
        "cmd sub sub ? ? | wrong-args@4",
    ),
    (
        r"binary encode foo abc",
        "cmd sub ? ? | unknown-subcommand@2",
    ),
    (r"info default p b", "cmd sub ? ? | wrong-args@-"),
    (r"info cmdcount x", "cmd sub ? | wrong-args@2"),
    (
        r"info class methods C -foo",
        "cmd sub sub ? ? | unknown-option@4",
    ),
    (
        r"info object isa typeof o",
        "cmd sub sub sub ? | wrong-args@-",
    ),
    (
        r"info object isa foo o",
        "cmd sub sub ? ? | unknown-subcommand@3",
    ),
    (r"interp create -foo", "cmd sub ? | unknown-option@2"),
    (
        r"interp invokehidden {} -foo set x",
        "cmd sub ? ? ? ? | unknown-option@3",
    ),
    (r"namespace current x", "cmd sub ? | wrong-args@2"),
    (
        r"namespace ensemble create -command",
        "cmd sub sub ? | missing-option-value@3",
    ),
    (
        r"namespace ensemble create -foo 1",
        "cmd sub sub ? ? | unknown-option@3",
    ),
    (
        r"namespace ensemble c",
        "cmd sub ? | ambiguous-subcommand@2",
    ),
    (r"namespace eval ns", "cmd sub ? | wrong-args@-"),
    (
        r"namespace which -foo set",
        "cmd sub ? ? | unknown-option@2",
    ),
    (
        r"package ifneeded foo 1.0 {} x",
        "cmd sub ? ? ? ? | wrong-args@5",
    ),
    (r"package prefer latest x", "cmd sub ? ? | wrong-args@3"),
    (r"package vsatisfies 1", "cmd sub ? | wrong-args@-"),
    (
        r"chan copy $f $g -foo 1",
        "cmd sub ? ? ? ? | unknown-option@4",
    ),
    (
        r"chan event $f readable {} x",
        "cmd sub ? ? ? ? | wrong-args@5",
    ),
    (
        r"chan read -nonewline stdin 10",
        "cmd sub ? ? ? | wrong-args@4",
    ),
    (r"chan pipe x", "cmd sub ? | wrong-args@2"),
    (r"clock clicks -m", "cmd sub ? | ambiguous-option@2"),
    (
        r"clock format $t -foo 1",
        "cmd sub ? ? ? | unknown-option@3",
    ),
    (
        r"clock format $t -format",
        "cmd sub ? ? | missing-option-value@3",
    ),
    (
        r"clock scan 2020-01-01 -validate 1",
        "cmd sub ? ? ? | unknown-option@3",
    ),
    (
        r"trace add foo p enter list",
        "cmd sub ? ? ? ? | unknown-subcommand@2",
    ),
    (
        r"trace add variable x write",
        "cmd sub sub ? ? | wrong-args@-",
    ),
    (r"trace vinfo x y", "cmd sub ? ? | wrong-args@3"),
    (
        r"zlib gunzip $gz -headerVar",
        "cmd sub ? ? | missing-option-value@3",
    ),
    (
        r"zlib push gzip $g -foo 9",
        "cmd sub ? ? ? ? | unknown-option@4",
    ),
    (
        r"zlib stream gunzip -header 1",
        "cmd sub sub ? ? | wrong-args@3",
    ),
    (
        r"zlib stream decompress -level 9",
        "cmd sub sub ? ? | unknown-option@3",
    ),
    (r"zlib stream g", "cmd sub ? | ambiguous-subcommand@2"),
    (r"zlib c abc", "cmd ? ? | ambiguous-subcommand@1"),
    (
        r"tcl::prefix match -foo {apple banana} a",
        "cmd sub ? ? ? | unknown-option@2",
    ),
    (r"tcl::tm::roots", "cmd | wrong-args@-"),
    (r"tcl::tm::path list x", "cmd sub ? | wrong-args@2"),
];

/// Ensemble calls that tclsh 8.6.14 rejects with "wrong # args", a bad
/// option, or an unknown or ambiguous subcommand.
#[test]
fn ensembles_reject_invalid_calls() {
    let reg = Registry::bundled();
    for (src, expected) in ENSEMBLE_INVALID_CALLS {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

#[test]
fn tcloo_complete() {
    assert_group_complete("tcloo");
}

#[test]
fn packages_complete() {
    assert_group_complete("packages");
}

#[test]
fn math_complete() {
    assert_group_complete("math");
}

#[test]
fn tcloo_table() {
    let reg = Registry::bundled();
    let table: &[(Dialect, &str, &str)] = &[
        (
            Dialect::Tcl,
            r"oo::class create C {method m {} {}}",
            "cmd sub value oo-define",
        ),
        // Not "cmd sub": tclsh 8.6.14 rejects the call
        // ("unknown method \"new\": must be create or destroy") and the
        // oo::class manual says the oo::class object hides `new`.
        (
            Dialect::Tcl,
            r"oo::class new",
            "cmd ? | unknown-subcommand@1",
        ),
        (
            Dialect::OoDefine,
            r"constructor {a} {b}",
            "cmd params script:proc",
        ),
        (Dialect::OoDefine, r"destructor {b}", "cmd script:proc"),
        (Dialect::OoDefine, r"variable a b", "cmd value value"),
        (Dialect::OoDefine, r"superclass A", "cmd value"),
        (Dialect::Tcl, r"variable a", "cmd var:n+"),
        (Dialect::Tcl, r"next a", "cmd value"),
        (Dialect::Tcl, r"my m a", "cmd value value"),
    ];
    for (dialect, src, expected) in table {
        assert_eq!(bd(&reg, *dialect, src), *expected, "src: {src}");
    }
}

#[test]
fn packages_table() {
    let reg = Registry::bundled();
    let table: &[(&str, &str)] = &[
        (
            r"tcltest::test t-1 {d} -body {a} -result 1",
            "cmd value value opt optval:script opt optval:value",
        ),
        (
            r"tcltest::test t-1 {d} {a} 1",
            "cmd value value script value",
        ),
        (
            r"tcltest::test t-1 {d} {unix} {a} 1",
            "cmd value value value script value",
        ),
        (r"msgcat::mc hello", "cmd value"),
        (r"http::geturl $u -timeout 10", "cmd value opt optval:value"),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

/// A class definition script is re-parsed with the `TclOO` definition
/// commands, so the constructor body inside it is a nested script.
#[test]
fn class_body_end_to_end() {
    let src = "oo::class create C {\n    constructor {} {puts [my x]}\n}";
    let root = parse(src, &Registry::bundled()).syntax_node();
    let body = root
        .descendants()
        .find(|n| n.kind() == SyntaxKind::BRACED_WORD && n.text() == "{puts [my x]}")
        .expect("the constructor body");
    assert!(
        body.children().any(|c| c.kind() == SyntaxKind::SCRIPT),
        "constructor body not parsed as a script: {body:#?}"
    );
}

const TCLOO_VALID_CALLS: &[(Dialect, &str)] = &[
    (Dialect::Tcl, r"oo::class create C1"),
    (Dialect::Tcl, r"oo::class create C2 {method m {} {}}"),
    (Dialect::Tcl, r"oo::class create C3 {}"),
    (Dialect::Tcl, r"oo::class destroy"),
    (Dialect::Tcl, r"oo::object create o2"),
    (Dialect::Tcl, r"oo::object create o3 x y"),
    (Dialect::Tcl, r"oo::object new"),
    (Dialect::Tcl, r"oo::object new a"),
    (Dialect::Tcl, r"oo::object destroy"),
    (Dialect::Tcl, r"oo::copy o"),
    (Dialect::Tcl, r"oo::copy o o4"),
    (Dialect::Tcl, r"oo::copy o o5 ns5"),
    (Dialect::Tcl, r"oo::copy o {} {}"),
    (Dialect::Tcl, r"oo::define A {method y {} {}}"),
    (Dialect::Tcl, r"oo::define A method y {} {}"),
    (Dialect::Tcl, r"oo::define A constructor {a} {set a}"),
    (Dialect::Tcl, r"oo::define A destructor {}"),
    (Dialect::Tcl, r"oo::define A deletemethod m"),
    (Dialect::Tcl, r"oo::define A deletemethod m n"),
    (Dialect::Tcl, r"oo::define A export m"),
    (Dialect::Tcl, r"oo::define A export m n"),
    (Dialect::Tcl, r"oo::define A unexport m"),
    (Dialect::Tcl, r"oo::define A filter"),
    (Dialect::Tcl, r"oo::define A filter -append m"),
    (Dialect::Tcl, r"oo::define A filter -clear"),
    (Dialect::Tcl, r"oo::define A filter -set m n"),
    (Dialect::Tcl, r"oo::define A forward f puts"),
    (Dialect::Tcl, r"oo::define A forward f puts -nonewline"),
    (Dialect::Tcl, r"oo::define A mixin"),
    (Dialect::Tcl, r"oo::define A mixin M"),
    (Dialect::Tcl, r"oo::define A mixin -append M"),
    (Dialect::Tcl, r"oo::define A mixin -set M"),
    (Dialect::Tcl, r"oo::define A mixin -clear"),
    (Dialect::Tcl, r"oo::define A renamemethod m mm"),
    (Dialect::Tcl, r"oo::define A self method sm {} {}"),
    (Dialect::Tcl, r"oo::define A self {method sm {} {}}"),
    (Dialect::Tcl, r"oo::define A self forward f puts"),
    (Dialect::Tcl, r"oo::define B superclass A"),
    (Dialect::Tcl, r"oo::define B superclass"),
    (Dialect::Tcl, r"oo::define B superclass -append M"),
    (Dialect::Tcl, r"oo::define B superclass -set A M"),
    (Dialect::Tcl, r"oo::define B superclass -clear"),
    (Dialect::Tcl, r"oo::define A variable x y"),
    (Dialect::Tcl, r"oo::define A variable -append z"),
    (Dialect::Tcl, r"oo::define A variable -clear"),
    (Dialect::Tcl, r"oo::define A variable -set a"),
    (Dialect::Tcl, r"oo::define A variable"),
    (Dialect::Tcl, r"oo::define A con {} {}"),
    (Dialect::Tcl, r"oo::define A met y {} {}"),
    (Dialect::Tcl, r"oo::define B sup A"),
    (Dialect::Tcl, r"oo::objdefine o {method m {} {}}"),
    (Dialect::Tcl, r"oo::objdefine o method m {} {}"),
    (Dialect::Tcl, r"oo::objdefine o class A"),
    (Dialect::Tcl, r"oo::objdefine o deletemethod om"),
    (Dialect::Tcl, r"oo::objdefine o deletemethod om on"),
    (Dialect::Tcl, r"oo::objdefine o export om"),
    (Dialect::Tcl, r"oo::objdefine o unexport om"),
    (Dialect::Tcl, r"oo::objdefine o filter"),
    (Dialect::Tcl, r"oo::objdefine o filter -append om"),
    (Dialect::Tcl, r"oo::objdefine o forward f puts a"),
    (Dialect::Tcl, r"oo::objdefine o mixin M"),
    (Dialect::Tcl, r"oo::objdefine o mixin -clear"),
    (Dialect::Tcl, r"oo::objdefine o mixin"),
    (Dialect::Tcl, r"oo::objdefine o renamemethod om om2"),
    (Dialect::Tcl, r"oo::objdefine o variable a b"),
    (Dialect::Tcl, r"oo::objdefine o variable -append c"),
    (Dialect::Tcl, r"oo::objdefine o variable"),
    (Dialect::Tcl, r"oo::objdefine o cl A"),
    (Dialect::Tcl, r"oo::objdefine o me m {} {}"),
    (Dialect::Tcl, r"my x"),
    (Dialect::Tcl, r"my x a b"),
    (Dialect::Tcl, r"my variable q"),
    (Dialect::Tcl, r"my variable"),
    (Dialect::Tcl, r"my varname q"),
    (Dialect::Tcl, r"my eval {set z 1}"),
    (Dialect::Tcl, r"self"),
    (Dialect::Tcl, r"self object"),
    (Dialect::Tcl, r"self class"),
    (Dialect::Tcl, r"self call"),
    (Dialect::Tcl, r"self method"),
    (Dialect::Tcl, r"self namespace"),
    (Dialect::Tcl, r"self next"),
    (Dialect::Tcl, r"self o"),
    (Dialect::Tcl, r"self cl"),
    (Dialect::Tcl, r"self na"),
    (Dialect::Tcl, r"self ne"),
    (Dialect::Tcl, r"next"),
    (Dialect::Tcl, r"next a b"),
    (Dialect::Tcl, r"nextto P"),
    (Dialect::Tcl, r"nextto P a b"),
    (Dialect::OoDefine, r"constructor {a} {set a}"),
    (Dialect::OoDefine, r"constructor {} {}"),
    (Dialect::OoDefine, r"destructor {}"),
    (Dialect::OoDefine, r"method y {} {}"),
    (Dialect::OoDefine, r"method y {a {b 1} args} {return}"),
    (Dialect::OoDefine, r"deletemethod m"),
    (Dialect::OoDefine, r"deletemethod m n"),
    (Dialect::OoDefine, r"export m"),
    (Dialect::OoDefine, r"export m n"),
    (Dialect::OoDefine, r"unexport m"),
    (Dialect::OoDefine, r"filter"),
    (Dialect::OoDefine, r"filter m"),
    (Dialect::OoDefine, r"filter -append m"),
    (Dialect::OoDefine, r"filter -clear"),
    (Dialect::OoDefine, r"filter -set m n"),
    (Dialect::OoDefine, r"forward f puts"),
    (Dialect::OoDefine, r"forward f puts -nonewline"),
    (Dialect::OoDefine, r"mixin M"),
    (Dialect::OoDefine, r"mixin -append M"),
    (Dialect::OoDefine, r"mixin"),
    (Dialect::OoDefine, r"mixin -set"),
    (Dialect::OoDefine, r"renamemethod m mm"),
    (Dialect::OoDefine, r"self method sm {} {}"),
    (Dialect::OoDefine, r"self {method sm {} {}}"),
    (Dialect::OoDefine, r"self forward f puts"),
    (Dialect::OoDefine, r"self variable a"),
    (Dialect::OoDefine, r"superclass A"),
    (Dialect::OoDefine, r"superclass"),
    (Dialect::OoDefine, r"superclass -append M"),
    (Dialect::OoDefine, r"superclass -set A M"),
    (Dialect::OoDefine, r"superclass -clear"),
    (Dialect::OoDefine, r"variable a b"),
    (Dialect::OoDefine, r"variable -append c"),
    (Dialect::OoDefine, r"variable"),
    (Dialect::OoDefine, r"variable -clear"),
    (Dialect::OoDefine, r"variable -set a"),
    (Dialect::OoObjDefine, r"class A"),
    (Dialect::OoObjDefine, r"deletemethod om"),
    (Dialect::OoObjDefine, r"export om"),
    (Dialect::OoObjDefine, r"unexport om"),
    (Dialect::OoObjDefine, r"filter"),
    (Dialect::OoObjDefine, r"filter om"),
    (Dialect::OoObjDefine, r"filter -append om"),
    (Dialect::OoObjDefine, r"forward f puts"),
    (Dialect::OoObjDefine, r"method m {} {}"),
    (Dialect::OoObjDefine, r"mixin M"),
    (Dialect::OoObjDefine, r"mixin -clear"),
    (Dialect::OoObjDefine, r"mixin"),
    (Dialect::OoObjDefine, r"renamemethod om om2"),
    (Dialect::OoObjDefine, r"variable a b"),
    (Dialect::OoObjDefine, r"variable -append c"),
    (Dialect::OoObjDefine, r"variable"),
    (Dialect::Tcl, r"oo::objdefine o un m"),
];

/// `TclOO` calls that tclsh 8.6.14 accepts (no "wrong # args", unknown
/// method or bad subcommand; runtime errors are fine). Method-context
/// calls (`my`, `self`, `next`, `nextto`) were run inside a method body,
/// and the `OoDefine`/`OoObjDefine` calls inside `oo::define`/
/// `oo::objdefine`. None may bind with an error: a signature that rejects
/// working code is a false positive.
#[test]
fn tcloo_accepts_valid_calls() {
    let reg = Registry::bundled();
    for (dialect, src) in TCLOO_VALID_CALLS {
        let got = bd(&reg, *dialect, src);
        assert!(
            got != "unknown" && !got.contains(" | "),
            "src: {src}\n got: {got}"
        );
    }
}

const TCLOO_INVALID_CALLS: &[(Dialect, &str, &str)] = &[
    (
        Dialect::Tcl,
        r"oo::class new",
        "cmd ? | unknown-subcommand@1",
    ),
    (Dialect::Tcl, r"oo::class create", "cmd sub | wrong-args@-"),
    (
        Dialect::Tcl,
        r"oo::class create C {} x",
        "cmd sub ? ? ? | wrong-args@4",
    ),
    (
        Dialect::Tcl,
        r"oo::class bogus",
        "cmd ? | unknown-subcommand@1",
    ),
    (
        Dialect::Tcl,
        r"oo::class destroy x",
        "cmd sub ? | wrong-args@2",
    ),
    (Dialect::Tcl, r"oo::object create", "cmd sub | wrong-args@-"),
    (
        Dialect::Tcl,
        r"oo::object destroy x",
        "cmd sub ? | wrong-args@2",
    ),
    (
        Dialect::Tcl,
        r"oo::object bogus",
        "cmd ? | unknown-subcommand@1",
    ),
    (Dialect::Tcl, r"oo::copy", "cmd | wrong-args@-"),
    (
        Dialect::Tcl,
        r"oo::copy o a b c",
        "cmd ? ? ? ? | wrong-args@4",
    ),
    (
        Dialect::Tcl,
        r"oo::define A constructor {}",
        "cmd ? ? ? | wrong-args@-",
    ),
    (
        Dialect::Tcl,
        r"oo::define A constructor {} {} x",
        "cmd ? ? ? ? ? | wrong-args@5",
    ),
    (
        Dialect::Tcl,
        r"oo::define A method m {}",
        "cmd ? ? ? ? | wrong-args@-",
    ),
    (
        Dialect::Tcl,
        r"oo::define A forward f",
        "cmd ? ? ? | wrong-args@-",
    ),
    (
        Dialect::Tcl,
        r"oo::define A renamemethod m",
        "cmd ? ? ? | wrong-args@-",
    ),
    (
        Dialect::Tcl,
        r"oo::define A renamemethod a b c",
        "cmd ? ? ? ? ? | wrong-args@5",
    ),
    (
        Dialect::Tcl,
        r"oo::define A de x",
        "cmd ? ? ? | ambiguous-subcommand@2",
    ),
    (
        Dialect::Tcl,
        r"oo::define A s x",
        "cmd ? ? ? | ambiguous-subcommand@2",
    ),
    (
        Dialect::Tcl,
        r"oo::define A bogus x",
        "cmd ? ? ? | unknown-subcommand@2",
    ),
    (
        Dialect::Tcl,
        r"oo::objdefine o class A B",
        "cmd ? ? ? ? | wrong-args@4",
    ),
    (
        Dialect::Tcl,
        r"oo::objdefine o method m {}",
        "cmd ? ? ? ? | wrong-args@-",
    ),
    (
        Dialect::Tcl,
        r"oo::objdefine o forward f",
        "cmd ? ? ? | wrong-args@-",
    ),
    (
        Dialect::Tcl,
        r"oo::objdefine o renamemethod a",
        "cmd ? ? ? | wrong-args@-",
    ),
    (
        Dialect::Tcl,
        r"oo::objdefine o constructor {} {}",
        "cmd ? ? ? ? | unknown-subcommand@2",
    ),
    (Dialect::Tcl, r"my", "cmd | wrong-args@-"),
    (Dialect::Tcl, r"nextto", "cmd | wrong-args@-"),
    (Dialect::Tcl, r"self object x", "cmd ? ? | wrong-args@2"),
    (Dialect::Tcl, r"self call x", "cmd ? ? | wrong-args@2"),
    (Dialect::OoDefine, r"constructor {}", "cmd ? | wrong-args@-"),
    (
        Dialect::OoDefine,
        r"constructor {} {} x",
        "cmd ? ? ? | wrong-args@3",
    ),
    (Dialect::OoDefine, r"destructor", "cmd | wrong-args@-"),
    (
        Dialect::OoDefine,
        r"destructor {} x",
        "cmd ? ? | wrong-args@2",
    ),
    (Dialect::OoDefine, r"method m {}", "cmd ? ? | wrong-args@-"),
    (
        Dialect::OoDefine,
        r"method m {} {} x",
        "cmd ? ? ? ? | wrong-args@4",
    ),
    (Dialect::OoDefine, r"deletemethod", "cmd | wrong-args@-"),
    (Dialect::OoDefine, r"export", "cmd | wrong-args@-"),
    (Dialect::OoDefine, r"unexport", "cmd | wrong-args@-"),
    (Dialect::OoDefine, r"forward f", "cmd ? | wrong-args@-"),
    (Dialect::OoDefine, r"renamemethod m", "cmd ? | wrong-args@-"),
    (
        Dialect::OoDefine,
        r"renamemethod m n o",
        "cmd ? ? ? | wrong-args@3",
    ),
    (Dialect::OoObjDefine, r"class", "cmd | wrong-args@-"),
    (Dialect::OoObjDefine, r"class A B", "cmd ? ? | wrong-args@2"),
    (
        Dialect::OoObjDefine,
        r"method m {}",
        "cmd ? ? | wrong-args@-",
    ),
    (
        Dialect::OoObjDefine,
        r"renamemethod om",
        "cmd ? | wrong-args@-",
    ),
    (Dialect::OoObjDefine, r"deletemethod", "cmd | wrong-args@-"),
];

/// `TclOO` calls that tclsh 8.6.14 rejects with "wrong # args", an unknown
/// method, or an unknown definition command.
#[test]
fn tcloo_rejects_invalid_calls() {
    let reg = Registry::bundled();
    for (dialect, src, expected) in TCLOO_INVALID_CALLS {
        assert_eq!(bd(&reg, *dialect, src), *expected, "src: {src}");
    }
}

/// Package and math calls that tclsh 8.6.14 accepts after `package
/// require` (no argument error; runtime errors such as a refused
/// connection or an unset package option are fine). None may bind with an
/// error.
#[test]
fn packages_accept_valid_calls() {
    let reg = Registry::bundled();
    let calls: &[&str] = &[
        r"http::config",
        r"http::config -useragent",
        r"http::config -useragent x -accept */*",
        r"http::formatQuery a b c d",
        r"http::formatQuery",
        r"http::quoteString {a b}",
        r"http::geturl $u",
        r"http::geturl $u -timeout 10",
        r"http::geturl $u -timeout 10 -headers {a b} -method GET -keepalive 0",
        r"http::geturl $u -query a=b -type text/plain",
        r"http::geturl $u -validate 1 -binary 1 -blocksize 100 -protocol 1.0 -strict 0",
        r"http::geturl $u -channel stdout -progress cb -handler cb -myaddr 127.0.0.1 -queryblocksize 10 -queryprogress cb",
        r"http::geturl $u -querychannel stdin",
        r"http::geturl $u -command cb",
        // http pads a trailing option without a value with "".
        r"http::geturl $u -channel",
        r"http::geturl $u -command",
        r"http::geturl $u -method",
        r"http::geturl $u -type",
        r"http::geturl $u -timeout 10 -query",
        r"http::register foo 99 socket",
        r"http::unregister https",
        r"http::registerError sock1",
        r"http::registerError sock1 msg",
        r"http::reset ::http::tk2",
        r"http::reset ::http::tk2 why",
        r"http::wait ::http::tk",
        r"http::data ::http::tk",
        r"http::status ::http::tk",
        r"http::code ::http::tk",
        r"http::ncode ::http::tk",
        r"http::size ::http::tk",
        r"http::meta ::http::tk",
        r"http::error ::http::tk",
        r"http::cleanup ::http::tk",
        r"msgcat::mc hello",
        r"msgcat::mc %s a",
        r"msgcat::mcexists hello",
        r"msgcat::mcexists -exactlocale hello",
        r"msgcat::mcexists -exactnamespace -exactlocale hello",
        r"msgcat::mcexists -exactlocale",
        r"msgcat::mcflmset {a b}",
        r"msgcat::mcflset a b",
        r"msgcat::mcflset a",
        r"msgcat::mcforgetpackage",
        r"msgcat::mcload /nonexistent",
        r"msgcat::mcloadedlocales loaded",
        r"msgcat::mcloadedlocales clear",
        r"msgcat::mclocale",
        r"msgcat::mclocale en",
        r"msgcat::mcmax a bb",
        r"msgcat::mcmax",
        r"msgcat::mcmset en {a b}",
        r"msgcat::mcpackageconfig get mcfolder",
        r"msgcat::mcpackageconfig isset mcfolder",
        r"msgcat::mcpackageconfig set unknowncmd {}",
        r"msgcat::mcpackageconfig unset loadcmd",
        r"msgcat::mcpackagelocale get",
        r"msgcat::mcpackagelocale set",
        r"msgcat::mcpackagelocale set en",
        r"msgcat::mcpackagelocale isset",
        r"msgcat::mcpackagelocale unset",
        r"msgcat::mcpackagelocale loaded",
        r"msgcat::mcpackagelocale preferences",
        r"msgcat::mcpackagelocale present en",
        r"msgcat::mcpackagelocale clear",
        r"msgcat::mcpreferences",
        r"msgcat::mcset en a b",
        r"msgcat::mcset en a",
        r"msgcat::mcunknown en a",
        r"msgcat::mcunknown en %s x",
        r"platform::generic",
        r"platform::identify",
        r"platform::patterns linux-x86_64",
        r"platform::shell::generic /usr/bin/tclsh8.6",
        r"platform::shell::identify /usr/bin/tclsh8.6",
        r"platform::shell::platform /usr/bin/tclsh8.6",
        r"tcltest::bytestring abc",
        r"tcltest::cleanupTests",
        r"tcltest::cleanupTests 1",
        r"tcltest::configure",
        r"tcltest::configure -verbose",
        r"tcltest::configure -verbose p -debug 0",
        r"tcltest::customMatch m {string equal}",
        r"tcltest::debug",
        r"tcltest::debug 0",
        r"tcltest::errorChannel",
        r"tcltest::errorChannel stderr",
        r"tcltest::errorFile",
        r"tcltest::getMatchingFiles",
        r"tcltest::getMatchingFiles /tmp /usr",
        r"tcltest::interpreter",
        r"tcltest::interpreter tclsh",
        r"tcltest::limitConstraints",
        r"tcltest::limitConstraints 0",
        r"tcltest::loadFile",
        r"tcltest::loadScript",
        r"tcltest::loadScript {set a 1}",
        r"tcltest::loadTestedCommands",
        r"tcltest::mainThread",
        r"tcltest::mainThread x",
        r"tcltest::makeDirectory d1",
        r"tcltest::makeDirectory d1 [pwd]",
        r"tcltest::makeFile {x} f1",
        r"tcltest::makeFile {x} f1 [pwd]",
        r"tcltest::match",
        r"tcltest::match *",
        r"tcltest::matchDirectories",
        r"tcltest::matchFiles *.test",
        r"tcltest::normalizeMsg abc",
        r"tcltest::normalizePath p",
        r"tcltest::normalizePath nosuch",
        r"tcltest::outputChannel",
        r"tcltest::outputChannel stdout",
        r"tcltest::outputFile",
        r"tcltest::preserveCore",
        r"tcltest::preserveCore 0",
        r"tcltest::removeDirectory d1",
        r"tcltest::removeDirectory d1 [pwd]",
        r"tcltest::removeFile f1",
        r"tcltest::removeFile f1 [pwd]",
        r"tcltest::saveState",
        r"tcltest::restoreState",
        r"tcltest::runAllTests",
        r"tcltest::runAllTests tclsh",
        r"tcltest::singleProcess",
        r"tcltest::skip",
        r"tcltest::skipDirectories",
        r"tcltest::skipFiles",
        r"tcltest::temporaryDirectory",
        r"tcltest::testsDirectory",
        r"tcltest::test t-1 d",
        r"tcltest::test t-1 d -body {set a 1} -result 1",
        r"tcltest::test t-1 d -setup {} -body {} -cleanup {} -result {} -constraints {} -match exact -returnCodes ok -errorCode * -output {} -errorOutput {}",
        r"tcltest::test t-1 d {set a 1} 1",
        r"tcltest::test t-1 d {} {set a 1} 1",
        r"tcltest::test t-1 d {-body {set a 1} -result 1}",
        r"tcltest::test t-1 d -body",
        r"tcltest::testConstraint unix",
        r"tcltest::testConstraint foo 1",
        r"tcltest::threadReap",
        r"tcltest::verbose",
        r"tcltest::verbose p",
        r"tcltest::viewFile nosuchfile",
        r"tcltest::viewFile nosuchfile [pwd]",
        r"tcltest::workingDirectory",
        r"tcltest::workingDirectory .",
        r"tcl::Lassign {1 2} a b",
        r"tcl::Lassign {1 2}",
        r"tcl::Lempty {}",
        r"tcl::Lget {{a b}} {0 1}",
        r"tcl::Lvarincr L 0",
        r"tcl::Lvarincr L 0 5",
        r"tcl::Lvarpop L",
        r"tcl::Lvarpop1 L",
        r"tcl::Lvarset L 0 x",
        r"tcl::OptKeyRegister {{-flag}} k1",
        r"tcl::OptKeyRegister {{-flag}}",
        r"tcl::OptKeyParse k {}",
        r"tcl::OptParse {{-flag}} {}",
        r"tcl::OptKeyDelete k",
        r"tcl::OptKeyError pre k",
        r"tcl::OptKeyError pre k 1",
        r"tcl::OptProc p1 {{-flag}} {return}",
        r"tcl::OptProcArgGiven -flag",
        r"tcl::SetMax m 1",
        r"tcl::SetMin m 1",
        r"tcl::mathop::+ 1 2 3",
        r"tcl::mathop::+",
        r"tcl::mathop::- 1",
        r"tcl::mathop::! 0",
        r"tcl::mathop::in a {a b}",
        r"::tcl::mathop::** 2 3",
        r"tcl::mathfunc::max 1 2",
        r"tcl::mathfunc::rand",
        r"tcl::mathfunc::atan2 1 2",
        r"tcl::mathfunc::abs -1",
    ];
    for src in calls {
        let got = b(&reg, src);
        assert!(
            got != "unknown" && !got.contains(" | "),
            "src: {src}\n got: {got}"
        );
    }
}

/// Package calls that tclsh 8.6.14 rejects with "wrong # args", an
/// unknown option or subcommand, or a missing option value.
#[test]
fn packages_reject_invalid_calls() {
    let reg = Registry::bundled();
    let table: &[(&str, &str)] = &[
        (r"http::quoteString", "cmd | wrong-args@-"),
        (r"http::quoteString a b", "cmd ? ? | wrong-args@2"),
        (r"http::register a b", "cmd ? ? | wrong-args@-"),
        (r"http::reset", "cmd | wrong-args@-"),
        (r"http::wait a b", "cmd ? ? | wrong-args@2"),
        (r"http::data", "cmd | wrong-args@-"),
        (r"http::unregister", "cmd | wrong-args@-"),
        (r"http::geturl", "cmd | wrong-args@-"),
        (r"http::registerError s a b", "cmd ? ? ? | wrong-args@3"),
        (r"msgcat::mc", "cmd | wrong-args@-"),
        (r"msgcat::mcexists", "cmd | wrong-args@-"),
        (r"msgcat::mcexists a b", "cmd ? ? | wrong-args@2"),
        (r"msgcat::mcexists -foo a", "cmd ? ? | unknown-option@1"),
        (r"msgcat::mclocale a b", "cmd ? ? | wrong-args@2"),
        (r"msgcat::mcpreferences x", "cmd ? | wrong-args@1"),
        (r"msgcat::mcset en", "cmd ? | wrong-args@-"),
        (r"msgcat::mcset en a b c", "cmd ? ? ? ? | wrong-args@4"),
        (r"msgcat::mcmset en", "cmd ? | wrong-args@-"),
        (
            r"msgcat::mcpackagelocale foo",
            "cmd ? | unknown-subcommand@1",
        ),
        (r"msgcat::mcpackagelocale get x", "cmd sub ? | wrong-args@2"),
        (
            r"msgcat::mcpackagelocale set a b",
            "cmd sub ? ? | wrong-args@3",
        ),
        (
            r"msgcat::mcpackageconfig set mcfolder",
            "cmd sub ? | wrong-args@-",
        ),
        (
            r"msgcat::mcpackageconfig get mcfolder x",
            "cmd sub ? ? | wrong-args@3",
        ),
        (
            r"msgcat::mcpackageconfig bogus mcfolder",
            "cmd ? ? | unknown-subcommand@1",
        ),
        (r"msgcat::mcforgetpackage x", "cmd ? | wrong-args@1"),
        (r"msgcat::mcload", "cmd | wrong-args@-"),
        (r"msgcat::mcloadedlocales", "cmd | wrong-args@-"),
        (r"platform::patterns", "cmd | wrong-args@-"),
        (r"platform::identify x", "cmd ? | wrong-args@1"),
        (r"platform::shell::generic", "cmd | wrong-args@-"),
        (r"tcltest::test t", "cmd ? | wrong-args@-"),
        (
            r"tcltest::test t d a b c d",
            "cmd ? ? ? ? ? ? | wrong-args@3",
        ),
        (r"tcltest::makeFile x", "cmd ? | wrong-args@-"),
        (r"tcltest::customMatch m", "cmd ? | wrong-args@-"),
        (r"tcltest::debug 1 2", "cmd ? ? | wrong-args@2"),
        (r"tcltest::normalizePath", "cmd | wrong-args@-"),
        (r"tcltest::viewFile", "cmd | wrong-args@-"),
        (r"tcltest::testConstraint", "cmd | wrong-args@-"),
        (r"tcltest::loadTestedCommands x", "cmd ? | wrong-args@1"),
        (r"tcl::Lempty", "cmd | wrong-args@-"),
        (r"tcl::OptProc a b", "cmd ? ? | wrong-args@-"),
        (r"tcl::Lvarset L 0", "cmd ? ? | wrong-args@-"),
        (r"tcl::SetMax m", "cmd ? | wrong-args@-"),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

/// Options and subcommands that Tcl 8.6.14 matches only in full, so the
/// binder must not accept a prefix of them. Each row was checked with
/// `tclsh8.6`.
#[test]
fn exactness_table() {
    let reg = Registry::bundled();
    let table: &[(&str, &str)] = &[
        (r"unset -nocomp x", "cmd var:n var:n"),
        (r"puts -nonew x", "cmd value value"),
        (r"file delete -forc x", "cmd sub ? ? | unknown-option@2"),
        (r"exec -ignore -- true", "cmd ? ? ? | unknown-option@1"),
        (
            r"binary encode he abc",
            "cmd sub ? ? | unknown-subcommand@2",
        ),
        (r"lsort -incr $l", "cmd opt sortlist"),
        (r"string len $s", "cmd sub value"),
        (r"history", "cmd"),
        (r"array get a", "cmd sub var:n"),
        (r"array names a", "cmd sub var:n"),
        (r"array size a", "cmd sub var:n"),
        (r"array exists a", "cmd sub var:n"),
        (r"array unset a", "cmd sub var:n"),
        (r"array statistics a", "cmd sub var:r"),
        (
            r"namespace upvar ns a b c d e f g h i j",
            "cmd sub value value var:n+ value var:n+ value var:n+ value var:n+ value var:n+",
        ),
    ];
    for (src, expected) in table {
        assert_eq!(b(&reg, src), *expected, "src: {src}");
    }
}

/// Every option and subcommand of the bundled data as
/// `path<TAB>name` lines: the paths `scripts/probe-prefixes.tcl` probes.
/// Handler commands (`if`, `after`, ...) own their words and list nothing.
fn option_paths() -> Vec<String> {
    fn walk(sig: &plume_signatures::CommandSig, path: &str, out: &mut Vec<String>) {
        match &sig.body {
            SigBody::Handler(_) => {}
            SigBody::Forms(forms) => {
                for opt in forms.iter().flat_map(|f| &f.options) {
                    out.push(format!("{path}\t{}", opt.name));
                }
            }
            SigBody::Subcommands(children) => {
                for child in children {
                    out.push(format!("{path}\t{}", child.name));
                    walk(child, &format!("{path} {}", child.name), out);
                }
            }
        }
    }
    let reg = Registry::bundled();
    let mut names: Vec<&str> = reg.names().collect();
    names.sort_unstable();
    let mut out = Vec::new();
    for name in names {
        if let Some(sig) = reg.get(name) {
            walk(sig, name, &mut out);
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|line| seen.insert(line.clone()));
    out
}

/// Prints `option_paths`; the committed copy is `scripts/probe-paths.txt`:
///
///     cargo test -p plume-signatures --test bundled dump_option_paths \
///         -- --ignored --nocapture | grep -P '\t' > scripts/probe-paths.txt
#[test]
#[ignore = "prints the paths for scripts/probe-prefixes.tcl"]
fn dump_option_paths() {
    for line in option_paths() {
        println!("{line}");
    }
}

fn repo_file(path: &str) -> String {
    let full = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("{full}: {e}"))
}

/// The probe script reads `scripts/probe-paths.txt`; it must list the data's
/// current options and subcommands.
#[test]
fn probe_paths_current() {
    let recorded: Vec<String> = repo_file("scripts/probe-paths.txt")
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(
        recorded,
        option_paths(),
        "regenerate with dump_option_paths"
    );
}

/// Whether the option or subcommand `name` at `path` carries `exact = true`
/// in the bundled data. `None` when the path doesn't exist.
fn is_exact(reg: &Registry, path: &str, name: &str) -> Option<bool> {
    let mut words = path.split(' ');
    let mut sig = reg.get(words.next()?)?;
    for word in words {
        let SigBody::Subcommands(children) = &sig.body else {
            return None;
        };
        sig = children.iter().find(|c| c.name == word)?;
    }
    match &sig.body {
        SigBody::Subcommands(children) => children.iter().find(|c| c.name == name).map(|c| c.exact),
        SigBody::Forms(forms) => {
            let mut found = forms
                .iter()
                .flat_map(|f| &f.options)
                .filter(|o| o.name == name)
                .map(|o| o.exact)
                .peekable();
            found.peek()?;
            Some(found.all(|e| e))
        }
        SigBody::Handler(_) => None,
    }
}

/// `scripts/probe-prefixes.out` is the committed output of
/// `tclsh8.6 scripts/probe-prefixes.tcl`: every `EXACT` line must be
/// `exact = true` in the bundled data and every `PREFIX` line must not be.
/// (Tests never run tclsh.)
#[test]
fn probe_results_recorded() {
    let reg = Registry::bundled();
    let out = repo_file("scripts/probe-prefixes.out");
    let (mut exact, mut prefix) = (0, 0);
    let mut wrong = Vec::new();
    for line in out.lines() {
        let words: Vec<&str> = line.split('\t').collect();
        let (kind, path, name) = match words[..] {
            [kind @ ("EXACT" | "PREFIX"), path, name, ..] => (kind, path, name),
            ["SKIP" | "UNSURE" | "NONE", ..] => continue,
            _ => panic!("unexpected line in probe-prefixes.out: {line:?}"),
        };
        let want = kind == "EXACT";
        if want {
            exact += 1;
        } else {
            prefix += 1;
        }
        if is_exact(&reg, path, name) != Some(want) {
            wrong.push(format!("{kind} {path} {name}"));
        }
    }
    assert!(exact > 0 && prefix > 0, "no results in probe-prefixes.out");
    assert!(
        wrong.is_empty(),
        "bundled data disagrees with the probe:\n  {}",
        wrong.join("\n  ")
    );
}

/// Library procs that Tcl autoloads or `package require`s: `pkg::create`,
/// `pkg_mkIndex` and the `safe` base commands.
#[test]
fn library_procs_known() {
    let reg = Registry::bundled();
    for name in [
        "pkg::create",
        "pkg_mkIndex",
        "safe::interpCreate",
        "safe::interpInit",
        "safe::interpConfigure",
        "safe::interpDelete",
        "safe::interpAddToAccessPath",
        "safe::interpFindInAccessPath",
        "safe::setLogCmd",
    ] {
        assert!(reg.get(name).is_some(), "{name} is not signed");
    }
}
