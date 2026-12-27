# flowlib: place-and-route helpers.
package require Tcl 8.6
package provide flowlib 2.1

namespace eval flowlib {
    variable root [file dirname [file normalize [info script]]]
    # The run directory that the flow's setup script chose.
    variable log_dir [file join $::run_dir logs]
    namespace export banner
}

source [file join [file dirname [info script]] util.tcl]
source [file join [file dirname [info script]] shapes.tcl]

proc flowlib::banner {title} {
    set rule [string repeat = 60]
    puts $rule
    puts "  $title"
    puts $rule
}

# The report of every shape is here, so that shapes.tcl stays geometry only.
oo::define flowlib::Shape method report {} {
    set area [flowlib::util::fmt_um2 [my area]]
    # deliberate: unknown-variable (the class declares "label")
    return [format "%-20s %12s" $lable $area]
}

oo::define flowlib::Shape method relabel {name} {
    set label $name
    return [self]
}
