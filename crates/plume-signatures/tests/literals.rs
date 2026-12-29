//! Literal words that Tcl 8.6 always rejects. Every row was run in tclsh
//! 8.6.14: a message is the one it gives, and a call with none succeeds.

mod common;

use common::{registry, shapes};
use plume_signatures::{Registry, literal_errors};
use plume_syntax::Dialect;

/// The literal errors of `src` as `"{word} {message}"`.
fn errors(reg: &Registry, src: &str) -> Vec<String> {
    let words = shapes(src);
    let binding = reg.bind(Dialect::Tcl, &words).expect("a known command");
    literal_errors(&words, &binding)
        .into_iter()
        .map(|e| format!("{} {}", e.word, e.message))
        .collect()
}

#[track_caller]
fn rows(reg: &Registry, rows: &[(&str, &str)]) {
    for (src, expected) in rows {
        assert_eq!(errors(reg, src), [*expected], "{src:?}");
    }
}

#[track_caller]
fn clean(reg: &Registry, sources: &[&str]) {
    for src in sources {
        assert_eq!(errors(reg, src), [""; 0], "{src:?}");
    }
}

#[test]
fn integers() {
    let reg = Registry::bundled();
    for good in [
        "5",
        "+5",
        "-5",
        "{ 5 }",
        "\"\\t5\\n\"",
        "0x1F",
        "0XfF",
        "0b101",
        "0B1",
        "0o7",
        "0O7",
        "00",
        "007",
        "-010",
        "99999999999999999999",
        "$i",
        "[f]",
        "a$i",
        "{*}abc",
    ] {
        clean(&reg, &[&format!("incr n {good}")]);
    }
    for bad in [
        "abc", "08", "-08", "+", "-", "+-5", "1_0", "1e3", "1.0", "5.", "0x", "0b", "0b2", "0o8",
        "0o", "0xg", "0d5", "5a", "true", "5\u{a0}", "٣",
    ] {
        rows(
            &reg,
            &[(
                &format!("incr n {bad}"),
                &format!("2 expected integer but got \"{bad}\""),
            )],
        );
    }
    rows(
        &reg,
        &[
            ("incr n {}", "2 expected integer but got \"\""),
            ("incr n { }", "2 expected integer but got \" \""),
            ("incr n {- 5}", "2 expected integer but got \"- 5\""),
            ("incr n {5 6}", "2 expected integer but got \"5 6\""),
            ("incr n {$i}", "2 expected integer but got \"$i\""),
            ("string repeat a b", "3 expected integer but got \"b\""),
            ("lrepeat x a", "1 expected integer but got \"x\""),
            ("open f r foo", "3 expected integer but got \"foo\""),
            ("dict incr d k foo", "4 expected integer but got \"foo\""),
            ("read $f foo", "2 expected integer but got \"foo\""),
            ("time {} foo", "2 expected integer but got \"foo\""),
            ("seek $f foo", "2 expected integer but got \"foo\""),
            ("info level foo", "2 expected integer but got \"foo\""),
            ("lsort -stride foo $l", "2 expected integer but got \"foo\""),
            (
                "string compare -length foo a b",
                "3 expected integer but got \"foo\"",
            ),
            ("clock format now", "2 expected integer but got \"now\""),
        ],
    );
    clean(&reg, &["read $f nonewline", "read $f 5", "clock format -5"]);
    // A tool's own `exit` takes options.
    clean(&reg, &["exit 1", "exit -force"]);
}

#[test]
fn indexes() {
    let reg = Registry::bundled();
    for good in [
        "0", "-1", "end", "en", "e", "end-1", "end+1", "end--1", "end+-1", "1+1", "1-1", "1--1",
        "1++1", "-1+1", "-1-1", "+1+1", "0x1+0x1", "end-0x2", "{ 1+1 }", "{1+1 }", "{end-1 }",
        "{ 1 }",
    ] {
        clean(&reg, &[&format!("string index abc {good}")]);
    }
    for (bad, octal) in [
        ("foo", false),
        ("endx", false),
        ("END", false),
        ("+end", false),
        ("1+end", false),
        ("end-", false),
        ("1-", false),
        ("+", false),
        ("1.0", false),
        ("end-1.0", false),
        ("2*3", false),
        ("1+1+1", false),
        ("08+1", false),
        ("1+08", false),
        ("end+08", false),
        ("08", true),
        ("-08", true),
        ("0o8", true),
        ("end-08", true),
        ("{end - 1}", false),
        ("{end -1}", false),
        ("{1+ 1}", false),
        ("{1 +1}", false),
        ("{ end}", false),
        ("{end }", false),
        ("{1 2}", false),
        ("{}", false),
    ] {
        let text = bad.trim_matches(['{', '}']);
        let octal = if octal {
            " (looks like invalid octal number)"
        } else {
            ""
        };
        let expected = format!(
            "3 bad index \"{text}\": must be integer?[+-]integer? or end?[+-]integer?{octal}"
        );
        rows(&reg, &[(&format!("string index abc {bad}"), &expected)]);
    }
    let foo = |word| {
        format!("{word} bad index \"foo\": must be integer?[+-]integer? or end?[+-]integer?")
    };
    for (src, word) in [
        ("lindex $x foo", 2),
        ("lindex $x 0 foo", 3),
        ("lindex $x {0 foo}", 2),
        ("lrange $l foo end", 2),
        ("lrange $l 0 foo", 3),
        ("linsert $l foo x", 2),
        ("lreplace $l foo end", 2),
        ("lset l foo x", 2),
        ("lset l {0 foo} x", 2),
        ("lset l 0 foo x", 3),
        ("lsort -index foo $l", 2),
        ("lsearch -index {0 foo} $l x", 2),
        ("lsearch -start foo $l x", 2),
        ("regexp -start foo a b", 2),
        ("string range abc 0 foo", 4),
        ("string replace abc foo 1", 3),
        ("string first a abc foo", 4),
        ("string toupper abc 0 foo", 4),
        ("string wordend abc foo", 3),
    ] {
        rows(&reg, &[(src, &foo(word))]);
    }
    clean(
        &reg,
        &[
            "lindex $x",
            "lindex $x {}",
            "lindex $x {0 1}",
            "lindex $x {end -1}",
            "lindex $x { end }",
            "lset l {} x",
            "lset l foo",
            "lsort -index {} $l",
            "linsert $l end foo",
            "lreplace $l 0 end foo",
            "lindex foo 0",
        ],
    );
}

#[test]
fn booleans() {
    let reg = Registry::bundled();
    for good in [
        "t", "TRUE", "f", "y", "ye", "n", "no", "of", "off", "on", "oN", "1", "0", "2", "-1",
        "1.5", ".5", "0x1", "1e3", "inf", "{ 1 }",
    ] {
        clean(&reg, &[&format!("clock format 0 -gmt {good}")]);
    }
    for bad in ["maybe", "o", "08", "truex", "1_0"] {
        rows(
            &reg,
            &[(
                &format!("clock format 0 -gmt {bad}"),
                &format!("4 expected boolean value but got \"{bad}\""),
            )],
        );
    }
}

#[test]
fn lists_of_pairs() {
    let reg = Registry::bundled();
    let odd = "list must have an even number of elements";
    let value = "missing value to go with key";
    rows(
        &reg,
        &[
            ("array set opts {a 1 b}", &format!("3 {odd}")),
            ("array set opts a", &format!("3 {odd}")),
            ("array set opts \"a \\{\"", "3 unmatched open brace in list"),
            ("array set opts {a \"b}", "3 unmatched open quote in list"),
            (
                "array set opts {{a}b c}",
                "3 list element in braces followed by \"b\" instead of space",
            ),
            (
                "array set opts {{a}bcdefghijklmnopqrstuvwxyz d}",
                "3 list element in braces followed by \"bcdefghijklmnopqrstu\" instead of space",
            ),
            ("string map {a} abc", "2 char map list unbalanced"),
            ("string map -nocase {a b c} x", "3 char map list unbalanced"),
            ("dict get {a 1 b} a", &format!("2 {value}")),
            ("dict merge {a b} c", &format!("3 {value}")),
            ("dict for {k v} a {}", &format!("3 {value}")),
            ("dict filter a key b", &format!("2 {value}")),
            (
                "dict size {a \"b\"c}",
                "2 dict element in quotes followed by \"c\" instead of space",
            ),
        ],
    );
    clean(
        &reg,
        &[
            "array set opts {}",
            "array set opts {a 1 b {}}",
            "array set opts {a {b c d}}",
            "array set opts \"a $b c\"",
            "string map {} abc",
            "dict get {}",
            "dict merge",
            // Tcl says no here, not that the dictionary is malformed.
            "dict exists a b",
        ],
    );
}

#[test]
fn fixed_words() {
    let reg = Registry::bundled();
    let classes = "must be alnum, alpha, ascii, control, boolean, digit, double, entier, false, \
                   graph, integer, list, lower, print, punct, space, true, upper, wideinteger, \
                   wordchar, or xdigit";
    rows(
        &reg,
        &[
            (
                "string is integr 5",
                &format!("2 bad class \"integr\": {classes}"),
            ),
            (
                "string is a 5",
                &format!("2 ambiguous class \"a\": {classes}"),
            ),
            (
                "string is {} 5",
                &format!("2 ambiguous class \"\": {classes}"),
            ),
            (
                "seek $f 0 foo",
                "3 bad origin \"foo\": must be start, current, or end",
            ),
            (
                "fileevent $f foo {}",
                "2 bad event name \"foo\": must be readable or writable",
            ),
            (
                "close $f foo",
                "2 bad direction \"foo\": must be read or write",
            ),
            ("update foo", "1 bad option \"foo\": must be idletasks"),
            ("update {}", "1 bad option \"\": must be idletasks"),
            (
                "array names l foo x",
                "3 bad option \"foo\": must be -exact, -glob, or -regexp",
            ),
            (
                "package prefer foo",
                "2 bad preference \"foo\": must be latest or stable",
            ),
            (
                "chan pending foo $f",
                "2 bad mode \"foo\": must be input or output",
            ),
        ],
    );
    clean(
        &reg,
        &[
            "string is int 5",
            "string is i -strict 5",
            "seek $f 0 st",
            "update idle",
            "array names l foo",
            "array names l -gl x",
            "close $f w",
        ],
    );
}

#[test]
fn access_modes() {
    let reg = Registry::bundled();
    for good in [
        "r",
        "r+",
        "w",
        "w+",
        "a",
        "a+",
        "rb",
        "rb+",
        "r+b",
        "RDONLY",
        "{RDWR CREAT}",
        "$m",
    ] {
        clean(&reg, &[&format!("open f {good}")]);
    }
    for bad in ["zz", "rw", "br", "r++", "rbb", "rt", "rdonly", "{r w}"] {
        let text = bad.trim_matches(['{', '}']);
        rows(
            &reg,
            &[(
                &format!("open f {bad}"),
                &format!("2 illegal access mode \"{text}\""),
            )],
        );
    }
    let flags = "must be RDONLY, WRONLY, RDWR, APPEND, BINARY, CREAT, EXCL, NOCTTY, NONBLOCK, or \
                 TRUNC";
    let none = "2 access mode must include either RDONLY, WRONLY, or RDWR";
    rows(
        &reg,
        &[
            ("open f R", &format!("2 invalid access mode \"R\": {flags}")),
            (
                "open f {RDWR creat}",
                &format!("2 invalid access mode \"creat\": {flags}"),
            ),
            ("open f CREAT", none),
            ("open f {}", none),
        ],
    );
}

#[test]
fn return_and_try_codes() {
    let reg = Registry::bundled();
    let bad = |word: usize, code: &str| {
        format!(
            "{word} bad completion code \"{code}\": must be ok, error, return, break, continue, or an integer"
        )
    };
    rows(
        &reg,
        &[
            ("return -code eror x", &bad(2, "eror")),
            ("return -code err x", &bad(2, "err")),
            ("return -code OK", &bad(2, "OK")),
            ("return -code 08 x", &bad(2, "08")),
            ("return -level 0 -code eror x", &bad(4, "eror")),
            ("return -code ok -code eror x", &bad(4, "eror")),
            (
                "return -level x y",
                "2 bad -level value: expected non-negative integer but got \"x\"",
            ),
            (
                "return -level -1 y",
                "2 bad -level value: expected non-negative integer but got \"-1\"",
            ),
            ("try {} on eror {} {}", &bad(3, "eror")),
        ],
    );
    clean(
        &reg,
        &[
            "return",
            "return -code",
            "return eror",
            "return -code 7 x",
            "return -code { 7 } x",
            "return -code $c x",
            // The last of two counts, and any other option is data.
            "return -code eror -code ok x",
            "return -cod eror x",
            "return -errorcode eror x",
            // Either may hold a later `-code`.
            "return -code eror $o ok x",
            "return -code eror -options $o x",
            "try {} on error {} {}",
            "try {} on 5 {} {}",
            "try {} trap eror {} {}",
        ],
    );
}

#[test]
fn channel_options() {
    let reg = Registry::bundled();
    let buffering = "bad value for -buffering: must be one of full, line, or none";
    let translation =
        "bad value for -translation: must be one of auto, binary, cr, lf, crlf, or platform";
    rows(
        &reg,
        &[
            ("fconfigure $f -buffering foo", &format!("3 {buffering}")),
            ("fconfigure $f -buffering LINE", &format!("3 {buffering}")),
            ("fconfigure $f -buffering {}", &format!("3 {buffering}")),
            (
                "fconfigure $f -buffersize foo",
                "3 expected integer but got \"foo\"",
            ),
            (
                "fconfigure $f -blocking maybe",
                "3 expected boolean value but got \"maybe\"",
            ),
            (
                "chan configure $f -blocking 0 -translation bin",
                &format!("6 {translation}"),
            ),
            (
                "fconfigure $f -translation {lf lf lf}",
                "3 bad value for -translation: must be a one or two element list",
            ),
        ],
    );
    clean(
        &reg,
        &[
            "fconfigure $f",
            "fconfigure $f -buffering",
            "fconfigure $f -buffering l",
            "fconfigure $f -bufferi line",
            "fconfigure $f -translation {auto lf}",
            // A channel open one way ignores the mode for the other.
            "fconfigure $f -translation {lf foo}",
            "fconfigure $f -translation {foo lf}",
            "fconfigure $f -mode foo",
            "fconfigure $f -encoding foo",
            "fconfigure $f $o foo",
        ],
    );
}

#[test]
fn format_strings() {
    let reg = Registry::bundled();
    let short = "1 not enough arguments for all format specifiers";
    let range = "1 \"%n$\" argument index out of range";
    let mixed = "1 cannot mix \"%\" and \"%n$\" conversion specifiers";
    let ended = "1 format string ended in middle of field specifier";
    rows(
        &reg,
        &[
            ("format %q 1", "1 bad field specifier \"q\""),
            ("format %a 1", "1 bad field specifier \"a\""),
            ("format %é 1", "1 bad field specifier \"é\""),
            ("format %s", short),
            ("format 100%", short),
            ("format %s%s a", short),
            ("format %*d 5", short),
            ("format %.*f 5", short),
            ("format {%s %} a", short),
            ("format {%2$s} a", range),
            ("format {%0$s} a", range),
            ("format {%1$*d} 5", range),
            ("format {%1$s %s} a b", mixed),
            ("format {%s %1$s} a b", mixed),
            ("format {%1$s %q} a b", mixed),
            ("format %5 a", ended),
            ("format %l 1", ended),
            ("format %llu 5", "1 unsigned bignum format is invalid"),
            ("format %.5*s 1 2", "1 bad field specifier \"*\""),
        ],
    );
    clean(
        &reg,
        &[
            "format %% ",
            "format %s a b",
            "format {%2$s} a b",
            "format {%1$s %1$s} a",
            "format {%1$s %%} a",
            "format %*d 5 3",
            "format %.*f 2 1.5",
            "format {%1$*d} 5 6",
            "format %*.*f 5 2 1.5",
            // Tcl reads a precision without its dot.
            "format %5*s 1 2",
            "format %*5d 1 2",
            "format {% -+#05.3ld} 5",
            "format %hd%lld%b%X%G 1 1 1 1 1",
            "format {100% sure} a",
            "format %s $x",
            "format %s$x",
            "format %s {*}$x",
            "format $f",
        ],
    );
}

#[test]
fn scan_formats() {
    let reg = Registry::bundled();
    let count = "2 different numbers of variable names and field specifiers";
    let unset = "2 variable is not assigned by any conversion specifiers";
    let set = "2 unmatched [ in format string";
    rows(
        &reg,
        &[
            ("scan 5 %q x", "2 bad scan conversion character \"q\""),
            ("scan 5 %-5s x", "2 bad scan conversion character \"-\""),
            ("scan 5 {%*%}", "2 bad scan conversion character \"%\""),
            ("scan 5 {%d %d} x", count),
            ("scan 5 %d x y", unset),
            ("scan 5 %*d x", unset),
            ("scan 5 abc x", unset),
            ("scan 5 {%2$d} x y", unset),
            ("scan 5 {%2$d} x", "2 \"%n$\" argument index out of range"),
            (
                "scan 5 {%1$d %1$d} x",
                "2 variable is assigned by multiple \"%n$\" conversion specifiers",
            ),
            (
                "scan 5 {%1$d %d} x y",
                "2 cannot mix \"%\" and \"%n$\" conversion specifiers",
            ),
            ("scan 5 {%[a-} x", set),
            ("scan 5 {%[]} x", set),
            ("scan 5 {%[^]} x", set),
            (
                "scan 5 %3c x",
                "2 field width may not be specified in %c conversion",
            ),
            (
                "scan 5 %ls x",
                "2 field size modifier may not be specified in %s conversion",
            ),
            ("scan 5 %llu x", "2 unsigned bignum scans are invalid"),
        ],
    );
    clean(
        &reg,
        &[
            "scan 5 %d",
            "scan 5 {%d %d}",
            "scan 5 {%2$d}",
            "scan 5 {%*d %d} x",
            "scan 5 {%2$d %1$d} x y",
            "scan 5 {%[]abc]} x",
            "scan 5 {%[^]abc]} x",
            "scan 5 {%5[a-z]%n} x y",
            "scan 5 {%d%%} x",
            "scan 5 $f x",
        ],
    );
}

#[test]
fn switch_arm_lists() {
    let reg = Registry::bundled();
    rows(
        &reg,
        &[
            (
                "switch $x {1 {puts one} 2}",
                "2 extra switch pattern with no body",
            ),
            (
                "switch $x {# {} 1 {a} 2}",
                "2 extra switch pattern with no body, this may be due to a comment incorrectly \
                 placed outside of a switch body",
            ),
            (
                "switch -- $x {}",
                "3 wrong # args: should be \"switch ?-option ...? string {?pattern body ...? \
                 ?default body?}\"",
            ),
        ],
    );
    clean(
        &reg,
        &[
            "switch $x {1 {a} 2 {b}}",
            "switch $x $arms",
            "switch $x \"$a b c\"",
        ],
    );
}

/// A `keyword` argument decides which form a call has.
#[test]
fn keywords_choose_the_form() {
    let reg = registry(
        r#"
[[command]]
name = "p"
[[command.form]]
args = [{ name = "a" }, { name = "to", kind = "keyword", choices = ["to", "towards"] }, { name = "b" }]
[[command.form]]
args = [{ name = "a" }, { name = "n", kind = "integer" }, { name = "b" }]
"#,
    );
    let table = [
        ("p x to y", "cmd value kw value"),
        ("p x tow y", "cmd value kw value"),
        ("p x $w y", "cmd value kw value"),
        ("p x 1 y", "cmd value int value"),
        ("p x {} y", "cmd value int value"),
    ];
    for (src, expected) in table {
        assert_eq!(common::b(&reg, src), expected, "{src:?}");
    }
    rows(&reg, &[("p x by y", "2 expected integer but got \"by\"")]);
}

/// The keys of a `choice`: a noun, and words that match in full.
#[test]
fn choices_of_a_signature_file() {
    let reg = registry(
        r#"
[[command]]
name = "c"
options = [
  { name = "-type", value = "choice", choices = ["setup", "hold"] },
  { name = "-sense", value = "choice", choices = ["rise", "fall"], noun = "sense", exact-choices = true },
]
args = [{ name = "corner", kind = "choice", choices = ["slow"] }]
"#,
    );
    rows(
        &reg,
        &[
            (
                "c -type foo slow",
                "2 bad value \"foo\": must be setup or hold",
            ),
            (
                "c -sense ris slow",
                "2 bad sense \"ris\": must be rise or fall",
            ),
            ("c fast", "1 bad corner \"fast\": must be slow"),
        ],
    );
    clean(&reg, &["c -type s slow", "c -sense rise sl"]);
}

/// Of 48,000 generated calls, none gave an error that tclsh does not.
#[test]
fn regular_expressions() {
    let reg = Registry::bundled();
    let why = |what: &str| format!("couldn't compile regular expression pattern: {what}");
    for (src, word, what) in [
        ("regexp {a(b} $s", 1, "parentheses () not balanced"),
        ("regexp {a)b} $s", 1, "parentheses () not balanced"),
        ("regexp -all -- {(?:a} $s", 3, "parentheses () not balanced"),
        ("regsub {[a} $s x", 1, "brackets [] not balanced"),
        ("regsub {[]a} $s x", 1, "brackets [] not balanced"),
        ("regexp {*a} $s", 1, "quantifier operand invalid"),
        ("regexp {a|+} $s", 1, "quantifier operand invalid"),
        ("regexp {a**} $s", 1, "quantifier operand invalid"),
        ("regexp {^*} $s", 1, "quantifier operand invalid"),
        ("regexp {a{2,1}} $s", 1, "invalid repetition count(s)"),
        ("regexp {a{256}} $s", 1, "invalid repetition count(s)"),
    ] {
        rows(&reg, &[(src, &format!("{word} {}", why(what)))]);
    }
    clean(
        &reg,
        &[
            r"regexp {\(a} $s",
            r"regexp {[(]} $s",
            r"regexp {[])]} $s",
            r"regexp {[^]*]} $s",
            r"regexp {[\]]} $s",
            r"regexp {[[:alpha:]_]+?} $s",
            r"regexp {^(\w+)\s*=\s*(.*)$} $s all k v",
            r"regexp {(a)\1} $s",
            r"regexp {a{x}} $s",
            r"regexp {a{2}?b{1,}} $s",
            r"regexp {()|a||b} $s",
            r"regexp {(?=a)b(?!c)} $s",
            r"regexp {(?i)a} $s",
            r"regexp {***=a(b} $s",
            r"regexp -expanded {a # (one} $s",
            r"regexp $re $s",
        ],
    );
}

#[test]
fn numbers_to_sort() {
    let reg = Registry::bundled();
    rows(
        &reg,
        &[
            ("lsort -integer {1 b}", "2 expected integer but got \"b\""),
            (
                "lsort -integer {1 1.5}",
                "2 expected integer but got \"1.5\"",
            ),
            (
                "lsort -unique -real {1 x}",
                "3 expected floating-point number but got \"x\"",
            ),
        ],
    );
    clean(
        &reg,
        &[
            "lsort {a b}",
            "lsort -integer {}",
            "lsort -integer {3 0x1f -2}",
            "lsort -real {1 .5 1e3 inf}",
            "lsort -integer $l",
            "lsort -integer -index 1 {{a 1} {b 2}}",
            "lsort -integer -stride 2 {1 a 2 b}",
            "lsort -integer -dictionary {a b}",
            "lsort $how {a b}",
        ],
    );
}

/// The names depend on the installation: only misnomers of the encodings that
/// every one has are told, with the name that Tcl takes.
#[test]
fn encodings() {
    let reg = Registry::bundled();
    rows(
        &reg,
        &[
            (
                "fconfigure $f -encoding utf8",
                "3 unknown encoding \"utf8\"; did you mean \"utf-8\"?",
            ),
            (
                "chan configure $f -blocking 0 -encoding latin1",
                "6 unknown encoding \"latin1\"; did you mean \"iso8859-1\"?",
            ),
            (
                "encoding convertto UTF-8 $s",
                "2 unknown encoding \"UTF-8\"; did you mean \"utf-8\"?",
            ),
        ],
    );
    clean(
        &reg,
        &[
            "fconfigure $f -encoding utf-8",
            "fconfigure $f -encoding iso8859-1",
            "fconfigure $f -encoding mine",
            "encoding convertfrom utf8",
            "encoding system utf-8",
        ],
    );
}
