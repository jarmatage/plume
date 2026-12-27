# Header comment for the file.
proc setup {design} {
    # a comment with an open brace { is balanced by this close }
    set name $design
    puts $name ;# trailing comment after a semicolon
    # a comment that ends with a backslash \
    continues onto this line as comment text
    return $name
}

namespace eval ::cfg {
    # another { in a comment, closed here }
    variable limit 10
}

create_clock -name clk   \
             -period     2.5 \
             -waveform   {0 1.25} \
             [get_ports clk_in]

set total [expr {1 + 2}]; # trailing after a bracket
puts done
