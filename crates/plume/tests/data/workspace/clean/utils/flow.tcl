# Flow utilities of another file that reach into their caller's frame
# (final review C2). Each sets a global that place.tcl reads, so the
# global-scope checks of the files this flow loads stay quiet.
source [file join [file dirname [info script]] helpers.tcl]

foreach {var val} {target_freq 500 max_util 0.7} {
    set_default $var $val
}
source_if_exists [file join [file dirname [info script]] overrides.tcl]

Corner create corner
set script {set hold_margin 0.05}
corner apply $script
set script {set setup_margin 0.1}
Cfg load $script

source [file join [file dirname [info script]] place.tcl]
