# Signoff reports for the block placed by run.tcl, run from the repository
# root:
#   innovus -execute "set design_name cpu_core" -init flow/signoff.tcl

lappend auto_path [file join [file dirname [info script]] .. pkg]
package require flowlib::geom
# deliberate: package-not-found (deps has vendorlib 1.4)
package require vendorlib 2.0
# deliberate: package-not-found (the package is flowlib::geom now)
package require flowshapes
# deliberate: source-not-found (the corner list is in scripts/setup.tcl)
source [file join [file dirname [info script]] corners.tcl]

set die [flowlib::Rect new die 1200.0 900.0]
puts [$die summary]

restoreDesign [file join runs $design_name place place.enc] $design_name
foreach corner $corners {
    report_timing -late -max_paths 50 -view ${corner}_setup \
        > [file join runs $design_name signoff $corner.tarpt]
}
