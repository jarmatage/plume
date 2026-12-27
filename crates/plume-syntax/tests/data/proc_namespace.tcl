namespace eval ::flow {
    variable stages {floorplan place cts route}

    proc run {design {effort high} args} {
        variable stages
        set results {}
        foreach stage $stages {
            if {$stage eq "route" && $effort ne "high"} {
                continue
            } elseif {$stage eq "cts"} {
                puts "clock tree for $design"
            } else {
                puts "running $stage ($effort)"
            }
            lappend results [string toupper $stage]
        }
        set i 0
        while {$i < [llength $args]} {
            incr i
        }
        return $results
    }

    proc report {design {mode summary} {fh stdout}} {
        puts $fh "report for $design: $mode"
    }
}

::flow::run top low -verbose
