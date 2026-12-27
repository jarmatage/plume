# Report helpers: dict walks, error handling and deferred work.
namespace eval ::report {
    variable cache [dict create]

    proc summarize {results} {
        set worst [dict create]
        dict for {corner paths} $results {
            dict set worst $corner [lindex [lsort -real -increasing $paths] 0]
        }
        return $worst
    }

    proc bump {name} {
        variable cache
        dict update cache $name count {
            if {![info exists count]} {set count 0}
            incr count
        }
    }

    proc slacks {paths} {
        return [lmap p $paths {
            expr {$p < 0 ? $p : 0}
        }]
    }

    proc with_level {script} {
        uplevel 1 $script
    }

    proc reset_status {} {
        uplevel #0 {
            set ::flow_status idle
        }
    }

    proc read_report {file} {
        try {
            set fh [open $file r]
            set data [read $fh]
        } trap {POSIX ENOENT} {msg} {
            return -code error "no report: $file"
        } on error {msg opts} {
            puts stderr "read failed: $msg"
            return -options $opts $msg
        } finally {
            if {[info exists fh]} {close $fh}
        }
        return $data
    }
}


after 1000 {
    puts "report timer fired"
}
set id [after idle [list ::report::bump idle]]
after cancel $id

report::with_level {
    set total 0
  foreach v {1 2 3} { incr total $v }
}
puts [report::summarize {ss {-0.1 0.2} tt {0.3 0.05}}]
