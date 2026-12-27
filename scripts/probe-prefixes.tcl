# Finds the options and subcommands that Tcl 8.6 matches only in full.
#
#     tclsh8.6 scripts/probe-prefixes.tcl > scripts/probe-prefixes.out
#
# plume's bundled signatures mark such names `exact = true`, so the binder
# doesn't accept a prefix Tcl would reject. The test `probe_results_recorded`
# (crates/plume-signatures/tests/bundled.rs) reads the committed output and
# never needs tclsh.
#
# Input: scripts/probe-paths.txt, one "<path><TAB><name>" line per option or
# subcommand of the bundled data (the ignored test `dump_option_paths` prints
# it). Names with the same path are siblings.
#
# For each name the script builds the shortest prefix that is unique among
# its siblings (at least "-x" for an option), calls the command with that
# prefix in a fresh child interpreter inside `catch`, and classifies the
# result. It does so twice: once as the bytecode compiler sees it, and once
# with an execution trace on the command, which makes Tcl run the command's
# own code instead. A full-name call with the same template is the control:
# if the control itself is rejected, the template is broken and the name is
# SKIPped.
#
# Output, tab-separated, one line per name:
#
#   EXACT   path name   Tcl rejects the prefix ("bad option ...: must be")
#   PREFIX  path name   Tcl accepts the prefix; "compiled-only" as a fourth
#                       column when only the bytecode compiler does (regexp
#                       -n for -nocase), not the command's own code
#   NONE    path name   no shorter unique prefix exists (nothing to probe)
#   SKIP    path ?name? ?why?   no safe template, or the control was rejected
#   UNSURE  path name why       the compiled and runtime calls disagree, or the
#                       prefix was ambiguous
#
# Subcommands are probed with a bare "<command> <prefix>": a resolved
# subcommand then fails with "wrong # args" (or succeeds), and an unresolved
# one with a rejection message. Options need a whole valid call, so each path
# with options has a template below ("@" stands for the option and its value).
#
# Safety: every probe runs in a fresh child interpreter with its working
# directory and TMPDIR inside a temporary directory this script creates and
# deletes. Templates only name files relative to it, run `exec` on `echo` and
# `true`, and touch the network only to listen on 127.0.0.1 (`socket -server`).
# Nothing calls `exit`.
#
# PROBE_DEBUG=1 prints every probe's error text to stderr.

package require Tcl 8.6

set here [file dirname [file normalize [info script]]]
set origin [pwd]
set base [expr {[info exists ::env(TMPDIR)] ? $::env(TMPDIR) : "/tmp"}]
set tmp [file join $base plume-probe-[pid]-[clock milliseconds]]
file mkdir $tmp
set ::env(TMPDIR) $tmp

# -- Templates ---------------------------------------------------------------

# T key ?-call script? ?-vals dict? ?-reject regexp? ?-prelude script?
#
# key is a path, or "<path><TAB><option>" to override one option. -call is
# the whole call, "@" standing for the option and its value words; -vals maps
# each option that takes a value to its value words, written as script text
# (`{{}}` is the empty word, `{$c}` a variable); -reject is
# a regexp for this command's rejection message, in place of the default;
# -prelude runs in the child first.
proc T {key args} {
    set ::tmpl($key) $args
}

# The default rejection messages: `bad option "-x": must be ...`, `unknown
# or ambiguous subcommand "x": must be ...`, `unknown method "x" ...`.
set defaultReject {^(bad|unknown|unknown or ambiguous|ambiguous)[a-z ]* "[^"]*"}

T "binary decode base64"   -call {binary decode base64 @ YWJj}
T "binary decode hex"      -call {binary decode hex @ 616263}
T "binary decode uuencode" -call {binary decode uuencode @ {}}
T "binary encode base64"   -call {binary encode base64 @ abc} \
    -vals {-maxlen 10 -wrapchar x}
T "binary encode uuencode" -call {binary encode uuencode @ abc} \
    -vals {-maxlen 10 -wrapchar x}
T "chan copy" -call {set a [open f1.txt]; set b [open w.txt w]; chan copy $a $b @} \
    -vals {-size 2 -command list}
# puts takes -nonewline only as its first of three words; a rejected prefix
# leaves three words that aren't a valid call.
T "chan puts" -call {set c [open w.txt w]; chan puts @ $c x} \
    -reject {^wrong # args|can not find channel named}
T "chan read" -call {set c [open f1.txt]; chan read @ $c} \
    -reject {can not find channel named|bad argument}
T "clock add" -call {clock add 0 1 hours @} \
    -vals {-gmt 1 -locale en -timezone UTC}
T "clock clicks" -call {clock clicks @}
T "clock format" -call {clock format 0 @} \
    -vals {-format %Y -gmt 1 -locale en -timezone UTC}
T "clock scan" -call {clock scan 1970 @} \
    -vals {-base 0 -format %Y -gmt 1 -locale en -timezone UTC}
T "exec" -call {exec @ echo hi}
T "fcopy" -call {set a [open f1.txt]; set b [open w.txt w]; fcopy $a $b @} \
    -vals {-size 2 -command list}
T "file copy"   -call {file copy @ f1.txt f3.txt}
T "file delete" -call {file delete @ f2.txt}
T "file link"   -call {file link @ lnk f1.txt}
T "file rename" -call {file rename @ f1.txt f3.txt}
T "glob" -call {glob -directory . @ *} \
    -vals {-directory . -path ./f -types f}
T "http::geturl" \
    -call {set c [open f1.txt]; http::geturl ftp://127.0.0.1/ @} \
    -vals {-binary 1 -blocksize 10 -channel {$c} -command list -handler list
           -headers {{}} -keepalive 0 -method GET -myaddr 127.0.0.1
           -progress list -protocol 1.0 -query {{}} -queryblocksize 10
           -querychannel {$c} -queryprogress list -strict 1 -timeout 100
           -type text/plain -validate 1} \
    -reject {^Unknown option}
foreach sub {methods} {
    T "info class $sub"  -call "oo::class create C; info class $sub C @"
    T "info object $sub" -call "oo::object create O; info object $sub O @"
}
T "interp cancel" -call {interp create s; interp cancel @ s}
T "interp create" -call {interp create @ s1}
T "interp invokehidden" \
    -call {interp create s -safe; interp invokehidden s @ pwd} \
    -vals {-namespace ::}
T "load"   -call {load @ nosuchlib}
T "unload" -call {unload @ nosuchlib}
T "lsearch" -call {lsearch @ {a b} a} \
    -vals {-index 0 -start 0}
T "lsort" -call {lsort @ {b a}} \
    -vals {-command {{string compare}} -index 0 -stride 2}
T "msgcat::mcexists" -call {msgcat::mcexists @ x}
T "namespace ensemble create" \
    -call {namespace eval n {namespace ensemble create @}} \
    -vals {-command ::ncmd -map {{}} -parameters {{}} -prefixes 1
           -subcommands {{}} -unknown {{}}}
T "namespace export" -call {namespace eval n {namespace export @ x}}
T "namespace import" \
    -call {namespace eval n {namespace export f; proc f {} {}}; namespace import @ n::f} \
    -reject {^no namespace specified in import pattern}
T "namespace which" -call {namespace which @ puts}
# A rejected "-e" is taken for the package name and "Tcl" for the version.
T "package present" -call {package present @ Tcl 8.6} \
    -reject {^expected version number but got "Tcl"}
T "package require" -call {package require @ Tcl 8.6} \
    -reject {^expected version number but got "Tcl"}
T "pkg::create" -call {pkg::create -name n -version 1.0 @} \
    -vals {-name n -version 1.0 -load {{x.so}} -source {{s.tcl}}}
T "pkg_mkIndex" -call {file mkdir lib; set c [open lib/a.tcl w]; puts $c "package provide aa 1.0"; close $c; pkg_mkIndex @ lib a.tcl} \
    -vals {-load x} \
    -reject {^unknown flag}
T "puts" -call {set c [open w.txt w]; puts @ $c x} \
    -reject {^wrong # args|can not find channel named}
T "read" -call {set c [open f1.txt]; read @ $c} \
    -reject {can not find channel named|bad argument}
T "regexp" -call {regexp @ {a} a} -vals {-start 0}
T "regexp\t-about" -call {regexp @ {a}}
T "regsub" -call {regsub @ {a} abc b} -vals {-start 0}
T "socket" -call {socket -server list -myaddr 127.0.0.1 @ 0} \
    -vals {-myaddr 127.0.0.1 -myport 0}
T "socket\t-server" -call {socket -myaddr 127.0.0.1 @ 0} -vals {-server list}
T "source" -call {source @ s.tcl} -vals {-encoding utf-8}
T "string compare" -call {string compare @ a b} -vals {-length 1}
T "string equal"   -call {string equal @ a b} -vals {-length 1}
T "string is" -call {string is integer @ 1} -vals {-failindex fi}
T "string map"   -call {string map @ {a b} abc}
T "string match" -call {string match @ a a}
T "subst" -call {subst @ x}
T "tcl::prefix match" -call {tcl::prefix match @ {a b} a} \
    -vals {-error {{}} -message x}
T "tcltest::test" \
    -prelude {rename puts {}; proc puts args {}} \
    -call {tcltest::test t1 d @} \
    -vals {-body {{}} -cleanup {{}} -constraints {{}} -errorCode * -errorOutput {{}}
           -match exact -output {{}} -result {{}} -returnCodes ok -setup {{}}} \
    -reject {^(bad|unknown)[a-z ]* "[^"]*"}
# A rejected "-c" is taken for the script, and {} for the time.
T "timerate" -call {timerate @ {} 1} -vals {-overhead 0} \
    -reject {^wrong # args|^expected integer but got ""}
# A rejected "-n" is taken for a variable name.
T "unset" -call {set x 1; unset @ x} \
    -reject {^can't unset "-}
T "zlib gunzip" -call {zlib gunzip [zlib gzip abc] @} \
    -vals {-buffersize 100 -headerVar hv}
T "zlib gzip" -call {zlib gzip abc @} -vals {-header {{}} -level 1}
T "zlib push" -call {set c [open w.txt w]; zlib push compress $c @} \
    -vals {-dictionary {{}} -header {{}} -level 1 -limit 10}
T "zlib push\t-limit" -call {set c [open f1.txt]; zlib push decompress $c @} \
    -vals {-limit 10}
foreach mode {compress decompress deflate gzip inflate} {
    T "zlib stream $mode" -call "zlib stream $mode @" \
        -vals {-dictionary {{}} -level 1 -header {{}}}
}
# Methods of the class objects themselves. `destroy` and `new` get one word
# too many, so a resolved method fails with "wrong # args" instead of
# destroying oo::object.
T "oo::class"  -call {oo::class @ X}
T "oo::object" -call {oo::object @ X}

# -- The probe -----------------------------------------------------------------

proc fresh {} {
    cd $::origin
    file delete -force $::tmp
    file mkdir $::tmp
    cd $::tmp
    foreach f {f1.txt f2.txt} {
        set c [open $f w]
        puts $c hello
        close $c
    }
    set c [open s.tcl w]
    puts $c "set zz 1"
    close $c
    file mkdir d
}

# The child's script for a call: {pre body}. `pre` runs first, on its own,
# and `body` is prelude plus the call with "@" replaced by `word`.
#
# With `dynamic`, `pre` puts an execution trace on the command. The bytecode
# compiler skips a command that has traces, so the call goes through the
# command's runtime implementation. The two can disagree: the compiler
# accepts "-n" for `regexp -nocase`, the runtime doesn't.
proc script {tmplKey path word dynamic} {
    global tmpl
    set prelude ""
    switch -glob -- $path {
        http::*    { set prelude "package require http" }
        msgcat::*  { set prelude "package require msgcat" }
        tcltest::* { set prelude "package require tcltest" }
    }
    set opts {}
    if {[info exists tmpl($tmplKey)]} {
        set opts $tmpl($tmplKey)
    }
    set call [dict get $opts -call]
    set pre ""
    set cmd [lindex [split $path " "] 0]
    if {$dynamic && [string first :: $cmd] < 0} {
        # Autoloaded commands (history, timerate, pkg_mkIndex) are procs,
        # which the compiler never special-cases.
        set pre "if {\[llength \[info commands $cmd\]\]} {trace add execution $cmd enter {apply {args {}}}}"
    }
    list $pre "$prelude\n[dget $opts -prelude {}]\n[string map [list @ $word] $call]"
}

# Runs a script from `script` in a fresh child interpreter: {code message}.
proc run {script} {
    lassign $script pre body
    fresh
    set i [interp create]
    set code [catch {
        $i eval $pre
        $i eval $body
    } msg]
    interp delete $i
    return [list $code $msg]
}

# dict get with a default (dict getdef is Tcl 9).
proc dget {d key default} {
    expr {[dict exists $d $key] ? [dict get $d $key] : $default}
}

proc rejected {msg re} {
    regexp $re $msg
}

# Shortest unique prefix of `name` among `siblings`, or "" if there is none
# shorter than the name itself. Options keep at least "-x".
proc shortest {name siblings} {
    set min [expr {[string index $name 0] eq "-" ? 2 : 1}]
    for {set n $min} {$n < [string length $name]} {incr n} {
        set p [string range $name 0 $n-1]
        set hits 0
        foreach s $siblings {
            if {[string first $p $s] == 0} {
                incr hits
            }
        }
        if {$hits == 1} {
            return $p
        }
    }
    return ""
}

proc debug {args} {
    if {[info exists ::env(PROBE_DEBUG)]} {
        puts stderr [join $args " "]
    }
}

proc probe {path name siblings} {
    global tmpl defaultReject
    set prefix [shortest $name $siblings]
    if {$prefix eq ""} {
        return [list NONE $path $name]
    }
    set isOption [expr {[string index $name 0] eq "-"}]
    set key $path
    set reject $defaultReject
    if {$isOption} {
        if {[info exists tmpl($path\t$name)]} {
            set key $path\t$name
        } elseif {![info exists tmpl($path)]} {
            return [list SKIP $path $name "no template"]
        }
        set opts $tmpl($key)
        set vals [dget $opts -vals {}]
        set reject [dget $opts -reject $defaultReject]
        set extra [dget $vals $name {}]
        set full "$name $extra"
        set short "$prefix $extra"
    } else {
        if {![info exists tmpl($path)]} {
            set tmpl($path) [list -call "$path @"]
        } else {
            set reject [dget $tmpl($path) -reject $defaultReject]
        }
        set key $path
        set full $name
        set short $prefix
    }
    lassign [run [script $key $path $full 0]] c1 m1
    lassign [run [script $key $path $full 1]] c1d m1d
    lassign [run [script $key $path $short 0]] c2 m2
    lassign [run [script $key $path $short 1]] c2d m2d
    debug "$path $name control($c1): $m1"
    debug "$path $name control-dynamic($c1d): $m1d"
    debug "$path $name prefix=${prefix}($c2): $m2"
    debug "$path $name prefix-dynamic=${prefix}($c2d): $m2d"
    if {[rejected $m1 $reject] || [rejected $m1d $reject]} {
        return [list SKIP $path $name "control rejected: [string range $m1 0 60]"]
    }
    set rejectedCompiled [rejected $m2 $reject]
    set rejectedDynamic [rejected $m2d $reject]
    if {$rejectedCompiled && $rejectedDynamic} {
        return [list EXACT $path $name]
    }
    if {$rejectedCompiled} {
        return [list UNSURE $path $name "only the compiled call rejects it"]
    }
    if {[regexp {^ambiguous} $m2] || [regexp {^ambiguous} $m2d]} {
        return [list UNSURE $path $name $m2]
    }
    if {$rejectedDynamic} {
        # Accepted wherever the command is compiled, which is the usual case
        # for a call with literal words. Treated as a prefix match: the
        # signature stays lenient.
        return [list PREFIX $path $name "compiled-only"]
    }
    return [list PREFIX $path $name]
}

# -- Main ----------------------------------------------------------------------

set f [open [file join $here probe-paths.txt]]
set rows {}
while {[gets $f line] >= 0} {
    lassign [split $line \t] path name
    lappend rows [list $path $name]
    dict lappend siblings $path $name
}
close $f

set results {}
try {
    foreach row $rows {
        lassign $row path name
        set r [probe $path $name [dict get $siblings $path]]
        lappend results [join $r \t]
    }
} finally {
    cd $origin
    file delete -force $tmp
}
puts [join $results \n]
