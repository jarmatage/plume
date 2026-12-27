# A queue of tool steps run in order, with retries. Every "deliberate:"
# comment marks a mistake the snapshot next to this file must report.

package require TclOO

oo::class create ::flow::Job {
    variable name script status attempts

    constructor {job_name job_script} {
        set name $job_name
        set script $job_script
        set status pending
        set attempts 0
    }

    method name {} {return $name}
    method attempts {} {return $attempts}
    method status {} {return $status}
    method run {} {
        incr attempts
        set status running
        if {[catch {exec {*}$script} result opts]} {
            set status failed
            return -options $opts $result
        }
        set status done
        return $result
    }
}

oo::class create ::flow::Queue {
    variable jobs max_retries log

    constructor {{retries 2}} {
        set jobs {}
        set max_retries $retries
        set log {}
    }

    method add {job_name job_script} {
        set job [::flow::Job new $job_name $job_script]
        lappend jobs $job
        return $job
    }

    # deliberate: proc-params
    method Log {args level} {
        lappend log [list [clock seconds] $level {*}$args]
    }

    method pending {} {
        set pending {}
        foreach job $jobs {
            if {[$job status] eq "pending"} {lappend pending $job}
        }
        # deliberate: missing-dollar
        return [llength pending]
    }

    method run_all {} {
        foreach job $jobs {
            while {[catch {$job run} err]} {
                # deliberate: unknown-variable (the constructor's parameter)
                if {[$job attempts] > $retries} {
                    my Log error "giving up on [$job name]: $err"
                    break
                }
            }
        }
        # deliberate: unused-variable
        set finished [clock seconds]
        return [llength $jobs]
    }

    method failed {} {
        set out {}
        foreach job $jobs {
            # deliberate: string-compare-op
            if {[$job status] != "done"} {lappend out [$job name]}
        }
        return $out
    }

    method requeue {queueName} {
        upvar 1 $queueName queue
        # deliberate: dollar-in-name
        foreach job [my failed] {lappend $queue $job}
    }

    method report {chan} {
        foreach entry $log {
            lassign $entry when level text
            # deliberate: unbraced-expr
            set age [expr [clock seconds]-$when]
            puts $chan "[format %6d $age]s $level: $text"
        }
    }
}

oo::class create ::flow::LoggedQueue {
    superclass ::flow::Queue
    variable chan

    constructor {path args} {
        set chan [open $path w]
        next {*}$args
    }
    destructor {close $chan}

    method add {job_name job_script} {
        my variable log
        puts $chan "queued $job_name ([llength $log] logged)"
        return [next $job_name $job_script]
    }
}
oo::define ::flow::LoggedQueue method path {} {return [self]}

set queue [::flow::LoggedQueue new queue.log 3]
$queue add place {place_opt_design}
$queue run_all
