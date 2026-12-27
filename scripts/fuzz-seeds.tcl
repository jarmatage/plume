#!/usr/bin/env tclsh8.6
# Cuts the files below some directories into seeds for the fuzz targets:
#
#     tclsh8.6 scripts/fuzz-seeds.tcl OUT MAX DIR...
#
# OUT is emptied, then holds pieces of at most MAX bytes. A file is cut between
# commands, as `info complete` finds them, so each piece parses as it did in
# its file. A command longer than MAX is cut between its lines, and a longer
# line anywhere. The pieces of a file, in order, are the file.

if {[llength $argv] < 3} {
    puts stderr "usage: fuzz-seeds.tcl out max dir..."
    exit 2
}
set dirs [lassign $argv out max]

proc files {dir} {
    set found {}
    foreach path [lsort [glob -nocomplain -directory $dir * .?*]] {
        if {[file tail $path] in {. ..}} continue
        if {[file isdirectory $path]} {
            lappend found {*}[files $path]
        } else {
            lappend found $path
        }
    }
    return $found
}

# The commands of `data`, each with its newline; a command longer than `max`
# as its lines, and a longer line in slices.
proc units {data max} {
    set units {}
    set command ""
    set lines {}
    foreach line [regexp -all -inline {[^\n]*\n|[^\n]+$} $data] {
        append command $line
        lappend lines $line
        if {![info complete $command]} continue
        lappend units {*}[fit $command $lines $max]
        set command ""
        set lines {}
    }
    lappend units {*}[fit $command $lines $max]
    return $units
}

proc fit {command lines max} {
    if {$command eq ""} {
        return {}
    }
    if {[string length $command] <= $max} {
        return [list $command]
    }
    set slices {}
    foreach line $lines {
        for {set at 0} {$at < [string length $line]} {incr at $max} {
            lappend slices [string range $line $at [expr {$at + $max - 1}]]
        }
    }
    return $slices
}

proc write {path data} {
    set file [open $path wb]
    puts -nonewline $file $data
    close $file
}

file delete -force $out
file mkdir $out
set count 0
foreach dir $dirs {
    foreach path [files $dir] {
        set file [open $path rb]
        set data [read $file]
        close $file
        set piece ""
        foreach unit [units $data $max] {
            if {[string length $piece] + [string length $unit] > $max} {
                write [file join $out [incr count]] $piece
                set piece ""
            }
            append piece $unit
        }
        if {$piece ne ""} {
            write [file join $out [incr count]] $piece
        }
    }
}
puts "fuzz-seeds: $count seeds in $out"
