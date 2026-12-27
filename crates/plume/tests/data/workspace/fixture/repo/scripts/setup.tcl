# Design setup, sourced by flow/run.tcl from the run directory. The tool's
# launch command sets design_name, and run.tcl reads it too.

set proj_root $env(PROJ_ROOT)
set netlist_dir [file join $proj_root netlist $design_name]
set run_dir [file join $proj_root runs $design_name $flow_mode]
set cpus 8
if {[info exists env(FLOW_CPUS)]} {
    set cpus $env(FLOW_CPUS)
}
set corners {ss_0p72v_125c tt_0p80v_25c ff_0p88v_m40c}
set lef_files [glob -nocomplain -directory [file join $proj_root lef] *.lef]
if {$flow_mode eq "signoff"} {
    lappend corners ss_0p72v_m40c
}
# deliberate: unknown-variable
set mmmc_file [file join $proj_root mmmc $design_nmae.view]

# The analysis views of the corners, for one check ("setup" or "hold").
proc corner_views {check} {
    global corners
    set views {}
    foreach corner $corners {
        lappend views ${corner}_$check
    }
    return $views
}
