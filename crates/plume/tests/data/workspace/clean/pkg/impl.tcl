oo::class create mypkg::Place {
    superclass mypkg::Base
    method step {} {
        return place
    }
}

oo::class create mypkg::Timed {
    method elapsed {} {
        my variable started
        if {![info exists started]} {
            set started [clock seconds]
        }
        return [expr {[clock seconds] - $started}]
    }
}

oo::class create mypkg::Route {
    superclass mypkg::Base
    mixin mypkg::Timed
    method step {} {
        return route
    }
}

# A method of Base defined in another file reads a variable Base declares.
oo::define mypkg::Base method last {} {
    return [lindex $log end]
}
