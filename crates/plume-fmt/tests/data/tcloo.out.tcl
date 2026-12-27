# Small TclOO model of a run directory and its jobs.
package require TclOO

oo::class create Job {
    variable name state cmd
    constructor {jobName command} {
        set name $jobName
        set cmd $command
        set state pending
    }

    method name {} {return $name}

    method run {} {
        set state running
        if {[catch {exec {*}$cmd} out opts]} {
            set state failed
            return -options $opts $out
        }
        set state done
        return $out
    }

    method state {} {return $state}
}

oo::class create TimedJob {
    superclass Job
    variable started elapsed
    constructor {args} {
        next {*}$args
        set elapsed 0
    }
    method run {} {
        set started [clock milliseconds]
        try {
            return [next]
        } finally {
            set elapsed [expr {[clock milliseconds] - $started}]
        }
    }
}

oo::define TimedJob method elapsed {} {
    return $elapsed
}

oo::define Job {
    method describe {} {
        return "[my name]: [my state]"
    }
}

set jobs [list]
foreach {n c} {syn {echo synth} sta {echo timing}} {
    lappend jobs [TimedJob new $n $c]
}
foreach j $jobs {
    $j run
    puts [format "%-6s %s (%d ms)" [$j name] [$j describe] [$j elapsed]]
}
