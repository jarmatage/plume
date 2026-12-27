# Placement blockages and regions, in microns.
namespace eval flowlib {}

# A shape with a label. Each subclass defines "area".
oo::class create flowlib::Shape {
    variable label
    constructor {name} {
        set label $name
    }
    method summary {} {
        return "$label: [flowlib::util::fmt_um2 [my area]]"
    }
    method Validate {} {
        if {[my area] <= 0} {
            error "$label has no area"
        }
    }
}

oo::class create flowlib::Rect {
    superclass flowlib::Shape
    variable w h
    constructor {name width height} {
        next $name
        set w $width
        set h $height
        my Validate
    }
    method area {} {
        return [expr {$w * $h}]
    }
    method scale {factor} {
        set w [expr {$w * $factor}]
        set h [expr {$h * $factor}]
        return [self]
    }
    # Grows the rectangle by a margin on every side.
    method halo {margin} {
        # deliberate: command-args (scale takes one factor)
        my scale [expr {($w + 2 * $margin) / $w}] [expr {($h + 2 * $margin) / $h}]
    }
}

oo::class create flowlib::Circle {
    superclass flowlib::Shape
    variable r
    constructor {name radius} {
        next $name
        set r $radius
    }
    method area {} {
        return [expr {3.14159265 * $r * $r}]
    }
    method describe {} {
        return "[my summary], radius $r"
    }
    method diameter {} {
        # deliberate: unknown-method (the radius is the variable r)
        return [expr {2 * [my radius]}]
    }
}
