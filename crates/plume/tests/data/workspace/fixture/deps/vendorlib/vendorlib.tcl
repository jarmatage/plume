# vendorlib: logging shared by the vendor's reference flows.
package provide vendorlib 1.4

namespace eval vendorlib {
    variable verbose 0
    namespace export log
}

proc vendorlib::init {args} {
    variable verbose
    if {"-verbose" in $args} {
        set verbose 1
    }
}

proc vendorlib::log {level msg} {
    variable verbose
    if {$verbose || $level ne "debug"} {
        puts "\[[string toupper $level]\] $msg"
    }
}
