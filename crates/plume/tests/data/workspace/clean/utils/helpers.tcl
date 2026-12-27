proc set_default {var val} {
    upvar 1 $var v
    if {![info exists v]} {
        set v $val
    }
}

proc source_if_exists {f} {
    if {[file exists $f]} {
        uplevel 1 [list source $f]
    }
}

oo::class create Corner {
    method apply {script} {
        uplevel 1 $script
    }
}

oo::class create Cfg {
    self method load {script} {
        uplevel 1 $script
    }
}
