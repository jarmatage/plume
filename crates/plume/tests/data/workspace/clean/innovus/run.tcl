# The Innovus flow, run from the repository root.
set tool innovus
# Review Focus 1: a path relative to the run directory, found at the root.
source scripts/setup.tcl

# Review Focus 3: this tool's report takes one argument.
proc report {stage} {
    puts "innovus: $stage"
}
source [file join [file dirname [info script]] .. shared.tcl]
report place

# Calls that run after the require, or never before it.
proc greet {} {
    mypkg::hello
}
after idle {mypkg::hello}

# Review Focus 5: a global the package reads, and one the tool provides.
set design top
puts "$tool in $tool_dir under $flow_root for [corner_list]"
lappend auto_path [file join [file dirname [info script]] .. pkg]
package require Tcl 8.6
package require mypkg 1.0
mypkg::hello
greet
if {[info exists env(FLOW_DEBUG)]} {
    puts "debug: $env(FLOW_DEBUG)"
}

# Review Focus 4, and objects of classes in other files. The calls are in
# a proc: at the top level, a call through `$p` is code plume reads only
# when no class has a `forward`, and Base has one, so it would turn off
# the global-scope checks of every file this flow loads.
proc place_and_route {} {
    set p [mypkg::Place new]
    $p run
    puts [$p last]
    $p say "placed"
    $p destroy
}
place_and_route
mypkg::Route create router
router run
puts [router elapsed]
