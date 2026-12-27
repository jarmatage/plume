# flowlib: the whole library. flowlib::geom: the geometry classes alone, for
# scripts that run outside the place-and-route tool.
package ifneeded flowlib 2.1 [list source [file join $dir main.tcl]]
package ifneeded flowlib::geom 1.0 "
    source [file join $dir util.tcl]
    source [file join $dir shapes.tcl]
    package provide flowlib::geom 1.0
"
