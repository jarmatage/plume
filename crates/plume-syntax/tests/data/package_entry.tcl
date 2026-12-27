# Entry point for the floorplan helper package.
package provide fphelper 1.2

package require Tcl 8.6
package require struct::list

set here [file dirname [info script]]
source [file join [file dirname [info script]] util.tcl]
source [file join $here lib floorplan.tcl]

namespace eval ::fphelper {
    variable version 1.2
    variable verbose 0
}

proc ::fphelper::version {} {
    variable version
    return $version
}

if {[info exists ::env(FPHELPER_DEBUG)]} {
    set ::fphelper::verbose 1
}
