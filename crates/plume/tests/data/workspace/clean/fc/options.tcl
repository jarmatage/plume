# Optional set-up, run on its own before the flow (fc -f fc/options.tcl).
# Nothing else sources it: the code plume can't read here (a relative
# source plume doesn't find, optional packages) turns off global-scope
# checks only for this file, and the flows keep theirs.

# Review Focus 1: a path relative to the run directory that only the run
# directory may hold.
source scripts/local_overrides.tcl

# Review Focus 2: optional and platform packages.
if {[catch {package require registry}]} {
    puts "no registry"
}
try {
    package require tbcload
} on error {} {}
package require Thread
