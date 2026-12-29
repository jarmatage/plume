# Utilities shared by the flow scripts. Every "deliberate:" comment marks a
# mistake the snapshot next to this file must report.

namespace eval ::util {
    variable settings
    array set settings {verbose 0 precision 3}
    variable stats
    array set stats {}
}

proc ::util::setting {key {default ""}} {
    variable settings
    if {![info exists settings($key)]} {
        return $default
    }
    return $settings($key)
}

proc ::util::verbose {} {
    # deliberate: unknown-variable (no "variable settings")
    return $settings(verbose)
}

proc ::util::bump {arrName key {by 1}} {
    if {$arrName eq ""} {
        namespace upvar ::util stats arr
    } else {
        upvar 1 $arrName arr
    }
    if {![info exists arr($key)]} {
        set arr($key) 0
    }
    return [incr arr($key) $by]
}

proc ::util::count_matches {pattern lines} {
    set count 0
    foreach line $lines {
        if {[string match -nocase $pattern $line]} {
            # deliberate: dollar-in-name
            incr $count
        }
    }
    return $count
}

proc ::util::histogram {values} {
    foreach v $values {
        incr bins([expr {int($v)}])
    }
    # deliberate: array-scalar-mismatch
    return [llength $bins]
}

proc ::util::severity {line} {
    # deliberate: suspicious-switch (a comment inside the arm list)
    switch -regexp -matchvar match -- $line {
        # most severe first
        {^\*\*ERROR: \((\w+-\d+)\)} {return [list error [lindex $match 1]]}
        {^\*\*WARN: \((\w+-\d+)\)} {return [list warning [lindex $match 1]]}
        default {return {}}
    }
}

# deliberate: proc-params
proc ::util::fmt {{digits 3} value} {
    return [format "%.${digits}f" $value]
}

proc ::util::warn {msg} {
    global errorInfo
    puts stderr "Warning: $msg\n$errorInfo"
}

proc ::util::parse_slack {line} {
    if {[regexp {slack\s+\(\w+\)\s+(-?[0-9.]+)} $line -> value]} {
        set slack $value
    }
    # deliberate: possibly-unset-variable (off by default)
    return $slack
}

proc ::util::dump {arrName} {
    upvar 1 $arrName arr
    # deliberate: brace-in-comment (both halves of a commented-out "if")
    # if {[::util::setting verbose]} {
    foreach {key value} [array get arr] {
        puts [format "%-20s %s" $key $value]
    }
    # }
}

# deliberate: proc-redefined
proc ::util::warn {msg {code ""}} {
    puts stderr "Warning $code: $msg"
}

# deliberate: redefined-builtin (an unconditional 8.5 backport replaces 8.6's lmap)
proc lmap {varName items body} {
    upvar 1 $varName item
    set out {}
    foreach item $items {lappend out [uplevel 1 $body]}
    return $out
}

# deliberate: unused-parameter (off by default)
proc ::util::summary {unused} {
    # deliberate: unopened-quote
    puts -nonewline"Summary:"
    ::util::dump ::util::stats
    # deliberate: misplaced-comment
    set total 0 # reset per call
    return $total
}

# deliberate: comment-continuation
# the report directory defaults to ./reports \
set ::util::report_dir ./reports
# deliberate: expr-syntax
if {[llength $argv] >} {puts "usage: procs.tcl"}
# deliberate: misspelled-proc
::util::histgoram {1 2 3}
