# Review Focus 4: an abstract base class. Its subclasses define "step".
oo::class create mypkg::Base {
    variable log
    constructor {} {
        set log {}
    }
    method run {} {
        lappend log [my step]
        return $log
    }
    forward say puts
}
