package provide mypkg 1.0

namespace eval mypkg {
    namespace export hello
    # Review Focus 5: the loader sets design before the require.
    variable top $::design
}
puts "mypkg for $design"

source [file join [file dirname [info script]] base.tcl]
source [file join [file dirname [info script]] impl.tcl]

proc mypkg::hello {} {
    variable top
    puts "hello $top"
}
