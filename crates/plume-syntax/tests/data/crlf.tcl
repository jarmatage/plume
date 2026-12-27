# Windows line endings throughout.
package require Tcl 8.6

proc greet {name {greeting hello}} {
    # comment inside body
    puts "$greeting, $name"
    if {$name eq ""} {
        return
    }
}

set cmd [list greet world]
create_clock -name clk \
    -period 2.5
expr {1 + 2}
