# The Fusion Compiler flow, run from the repository root.
set tool fc

# Review Focus 3: this tool's report takes two arguments.
proc report {stage detail} {
    puts "fc: $stage ($detail)"
}
source [file join [file dirname [info script]] .. shared.tcl]
report route full
