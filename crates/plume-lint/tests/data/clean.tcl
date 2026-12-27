# Idioms plume must accept without a single finding (default rules).
# Every rule task appends the negative cases of its own tests here.

package require Tcl 8.6

namespace eval ::flow {
    variable run_dir "./run"
    variable corners {ss tt ff}
    variable stage_status
    array set stage_status {}
}

proc ::flow::log {level msg} {
    variable run_dir
    puts "\[$level\] $msg ($run_dir)"
}

# A caller-side output variable through upvar.
proc ::flow::corner_count {result_var} {
    upvar 1 $result_var count
    variable corners
    set count [llength $corners]
    return $count
}

proc ::flow::report_timing_summary {design} {
    # The vendor command sets rpt by name.
    redirect -variable rpt {report_timing -max_paths 10}
    if {[regexp {slack \(VIOLATED\)\s+(-?[0-9.]+)} $rpt -> slack]} {
        ::flow::log WARN "$design: worst slack $slack"
    }
    return $rpt
}

proc ::flow::cell_names {cells} {
    set names {}
    foreach_in_collection cell $cells {
        lappend names [get_object_name $cell]
    }
    return $names
}

proc ::flow::with_stage {stage body} {
    variable stage_status
    set stage_status($stage) running
    if {[catch {uplevel 1 $body} err opts]} {
        set stage_status($stage) failed
        ::flow::log ERROR "$stage: $err"
        return -options $opts $err
    }
    set stage_status($stage) done
    return
}

proc ::flow::setting {name {default ""}} {
    global env
    if {[info exists env($name)]} {
        return $env($name)
    }
    return $default
}

proc ::flow::run_tool {tool args} {
    set cmd [list $tool {*}$args]
    if {[string equal $tool "echo"]} {
        return [eval [list exec] $cmd]
    }
    return [exec {*}$cmd]
}

proc ::flow::schedule {stage} {
    after idle [list ::flow::log INFO "scheduled $stage"]
}

oo::class create ::flow::Stage {
    variable name status

    constructor {stage_name} {
        set name $stage_name
        set status pending
    }

    method run {body} {
        set status running
        uplevel 1 $body
        set status done
        return $name
    }

    method status {} {
        return $status
    }
}

set stage [::flow::Stage new place]
$stage run {puts "placing"}
::flow::with_stage route {
    puts "routing"
}
::flow::corner_count n
puts "corners: $n"

# Lexical idioms.
set banner {two trailing spaces in braced data stay data  
}
set greeting "a quoted value may span lines
and keep its spacing"
# Long lines with a URL are fine: https://www.tcl-lang.org/man/tcl8.6/TclCmd/contents.htm#M1 and a longer tail to pass 100
# A doubled backslash at the end of a comment is no continuation \\
set color #ff0000
uplevel #0 {set ::flow::ready 1}
puts "a \"quoted\" word"
puts a\"b
set literal {a"b}
proc ::flow::commented_out {} {
    # if {$debug} {
    #     puts "tracing"
    # }
    ##Log stage done -\
        token $::flow::run_dir
    return
}
set trimmed [string trim "  x  " #]
if $stage=="1" {puts a} ;# noqa: unbraced-expr
puts a\ b
lappend total 1 \
    2
puts a ;# c
foo a # b

# Command-argument idioms.
proc ::flow::scale {value {factor 1} args} {
    return [expr {$value * $factor}]
}
::flow::scale 2
::flow::scale 2 3 extra more
::flow::scale {*}$argv
proc ::flow::pair {{a 1} b} { ;# noqa: proc-params
    return [list $a $b]
}
::flow::pair x y
unset -nocomplain flow_tmp
history
puts -nonewline stdout x
string length $total
lsort -integer -decreasing $argv
if {$total} {puts a} elseif {$argv} {puts b} else {puts c}
$argv x y

# Name and definition idioms.
string length $total
unset -nocomp flow_tmp
puts -nonewline stdout x
lsort -integer $argv
proc ::flow::apply_all {cmd args} {
    foreach item $args {
        {*}$cmd $item
    }
}
proc ::flow::redefined {a} {return $a}
if {![llength [info commands ::flow::fallback]]} {
    proc ::flow::fallback {a} {return $a}
}
if {$total} {
    proc ::flow::fallback {a b} {return $a}
}
namespace eval ::flow::cfg {
    proc set {key value} {return $value}
}
apply {{x {y 1} args} {list $x $y $args}} 1
oo::class create ::flow::Counter {
    variable count
    constructor {{start 0}} {set count $start}
    method next {{by 1} args} {incr count $by}
}
if {[info commands lassign] eq {}} {
    proc lassign {l args} {return $l}
}
proc ::flow::traced {a} {return $a}
rename ::flow::traced ::flow::traced_orig
proc ::flow::traced {args} {return [::flow::traced_orig {*}$args]}
rename exit ::flow::real_exit
proc exit {{code 0}} {
    ::flow::real_exit $code
}
proc ::flow::with_cleanup {body} {
    uplevel 1 $body
    if {[catch $body msg]} {
        return $msg
    }
    eval [list puts $body]
    after 100 $body
    after idle "puts $body"
    uplevel #0 {set ::flow::done 1}
    eval puts
}
proc ::flow::dispatch {kind args} {
    switch -- $kind {
        add - plus {return [expr {[lindex $args 0] + [lindex $args 1]}]}
        default {return {}}
    }
}
switch -glob -- $argv {
    #* {puts comment}
    -v {puts verbose}
}

# Expression idioms.
proc ::flow::exprs {a b l} {
    set sum [expr {$a + $b}]
    expr {$a + 1}
    expr 1 + 2
    if {$a} {puts yes}
    if {[llength $l] > 2} {puts long}
    while {$a < 3} {incr a}
    for {set i 0} {$i < 3} {incr i} {}
    expr {*}$l
    set mixed [expr {[string length $b] * 2}]
    if {$a == 1 || $a == 0x1F || $a == "1.5e3" || $a == " 12 "} {puts num}
    if {$b eq "abc" && $b ne {}} {puts str}
    if {$a == $b} {puts same}
    return [expr {$a < "abc" ? $sum : $mixed}]
}

# Variable idioms.
proc ::flow::v_param {a} {return $a}
proc ::flow::v_global {} {global g; return $g}
proc ::flow::v_redirect {} {redirect -variable r {x}; return $r}
proc ::flow::v_guarded {} {if {[info exists x]} {return $x}}
proc ::flow::v_upvar {n} {upvar 1 $n v; return $v}
proc ::flow::v_eval {c} {eval $c; return $x}
proc ::flow::v_env {} {return $::env(HOME)}
puts $flow_undefined
proc ::flow::v_loop {} {foreach x {1 2} {}; return $x}
oo::define ::flow::Elsewhere method m {} {return $w}
proc ::flow::v_unknown {} {my_unknown_cmd x; return $x}
proc ::flow::v_setter_caller {} {::flow::v_setit x; return $x}
proc ::flow::v_setit {n} {upvar 1 $n v; set v 1}
proc ::flow::v_lappend {} {lappend l a; return $l}
proc ::flow::v_catch {} {catch {foo} err; return $err}
proc ::flow::v_uplevel {} {uplevel 1 {puts $zz}}
proc ::flow::v_dynamic_set {n} {set $n 1}
proc ::flow::v_args args {return $args}
tcl::OptProc ::flow::v_opt {{-x}} {return $x}
namespace eval ::flow::vns {variable a; proc q {} {variable a; return $a}}
proc ::flow::v_used {} {set x 1; return $x}
proc ::flow::v_underscore {} {set _x 1}
proc ::flow::v_regexp {s} {regexp {(a)} $s -> m}
proc ::flow::v_foreach {l} {foreach {a b} $l {puts $a}}
proc ::flow::v_passed {} {set x 1; my_cmd x}
proc ::flow::v_subst {} {set x 1; subst {$x}}
proc ::flow::v_global_set {} {global g; set g 1}
set flow_top 1
proc ::flow::v_parray {} {array set a {x 1}; parray a}
proc ::flow::v_eval_after {cmd} {set x 1; eval $cmd}
proc ::flow::v_template {} {set t {$x}; set x 1; return [subst $t]}
proc ::flow::v_unused_args {args} {}
proc ::flow::v_unused_underscore {_a} {}
proc ::flow::v_param_passed {a} {my_cmd a}
proc ::flow::v_param_eval {a c} {eval $c}
proc ::flow::v_unset {} {set a(1) x; unset a; set a 2; return $a}
proc ::flow::v_array_set {} {array set a {}; set a(x) 1; return [array get a]}
proc ::flow::v_exists_element {} {set a 1; info exists a(x)}
proc ::flow::v_branches {c l} {if {$c} {lassign $l x a(1)} else {set a 2; return $a}}
proc ::flow::v_counter {} {set n 0; dict set f k [incr n]; return $f}
proc ::flow::v_quoted_setter {} {::flow::v_setit "res"; ::flow::v_setit {out}; return "$res $out"}
proc ::flow::v_quoted_unknown {} {
    my_cmd "res"
    redirect -variable "rpt" {report_timing}
    return $res$rpt
}
proc ::flow::v_quoted_passed {} {set x 1; my_cmd "x"}
proc ::flow::v_lmap {l} {set i 0; set idx [lmap x $l {incr i}]; return $idx}
proc ::flow::v_trace_cb {n1 n2 op} {upvar 1 $n1 v; if {$n2 ne ""} {return $v($n2)}; return $v}
proc ::flow::v_show {name} {
    upvar 1 $name v
    if {[array exists v]} {puts $v(k); return}
    puts $v
}
proc ::flow::v_array_unset {} {set a(1) x; array unset a; set a 2; return $a}

# Missing and misplaced dollars, possibly unset variables.
proc ::flow::d_unset_list {} {llength l}
proc ::flow::d_lappend {l} {lappend l x; return $l}
set flow_l {}
llength flow_l
proc ::flow::d_dict_key {name d} {dict get $d name}
proc ::flow::d_dollar {l} {llength $l}
proc ::flow::d_later {} {llength l; set l 1; return $l}
proc ::flow::d_upvar {name} {upvar 1 $name v; return $v}
proc ::flow::d_var_name {varName} {set $varName 1}
proc ::flow::d_global {g} {global $g}
proc ::flow::d_exists {v} {info exists $v}
proc ::flow::d_unset {v} {unset $v}
proc ::flow::d_suffix {v} {set ${v}_list 1}
proc ::flow::d_same {} {foreach v {Args statics} {upvar $v $v}; return $Args}
proc ::flow::d_indirect {} {foreach index {a b} {lappend out [set $index]}; return $out}
proc ::flow::u_branches {c} {if {$c} {set x 1} else {set x 2}; return $x}
proc ::flow::u_nested {} {set x 1; if {1} {puts $x}}
proc ::flow::u_switch {s} {switch $s {a {set x 1} default {set x 2}}; return $x}
proc ::flow::u_gets {f} {while {[gets $f line] >= 0} {puts $line}}
proc ::flow::u_catch {f} {
    if {[catch {set r [open $f]} msg]} {
        return -code error $msg
    }
    return $r
}
proc ::flow::u_for {n} {for {set i 0} {$i < $n} {incr i} {puts $i}}
proc ::flow::u_match {s} {if {[regexp {(a)} $s -> m]} {return $m}}
proc ::flow::u_default {v} {if {![regexp {(a)} $v -> d]} {set d .}; return $d}
proc ::flow::u_list {v} {foreach {major minor} [split $v .] break; return $major$minor}
proc ::flow::u_matchvar {s} {switch -regexp -matchvar m -- $s {{^a(b)} {return $m}}}
proc ::flow::u_lambda {} {set z 1; apply {{} {upvar 1 z q; puts $q}}}

# Top-level flow code next to names that only look misspelled: globals of the
# tool, words of their own, and variables set by a computed name.
set max_slack 0.1
set cell_size 4
set corners {slow fast}
set clock_period 2.0
puts "$max_stack $cell_site $corner"
foreach corner_name $corners {
    set clock_$corner_name [expr {$clock_period * 2}]
}
puts $clock_slow
lset_or_default clock_perod 2.0
puts $clock_perod
