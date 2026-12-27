# Place-and-route flow for one block, run from the repository root:
#   innovus -execute "set design_name cpu_core; set flow_mode place" \
#       -init flow/run.tcl
# Every "deliberate:" comment marks a mistake that fixture.findings reports.

lappend auto_path [file join [file dirname [info script]] .. pkg]
source scripts/setup.tcl

# deliberate: command-before-require
vendorlib::log info "$design_name: $flow_mode flow on $cpus CPUs"
package require vendorlib 1.2
package require flowlib 2.1
namespace import flowlib::util::*

vendorlib::init -verbose
flowlib::banner "$design_name place and route"

namespace eval flow {
    variable macros {ram0 120.0 40.0 ram1 120.0 40.0 rom0 80.0 60.0}
}

# Keep-out regions around the macros; returns their total area.
proc flow::blockages {} {
    variable macros
    set total 0.0
    foreach {name w h} $macros {
        set r [flowlib::Rect new $name $w $h]
        $r scale 1.1
        createPlaceBlockage -name ${name}_ko -type hard -box [list 0 0 $w $h]
        set total [expr {$total + [$r area]}]
        # deliberate: unknown-method (Shape has "summary")
        vendorlib::log info [$r summry]
    }
    return $total
}

# The IO ring keep-out.
proc flow::io_ring {} {
    # deliberate: command-args (a circle needs a radius)
    set ring [flowlib::Circle new io_ring]
    vendorlib::log info [$ring summary]
    # deliberate: unknown-method (Validate isn't exported)
    $ring Validate
    return [$ring area]
}

proc flow::timing_summary {stage} {
    redirect -variable rpt {report_timing -late -max_paths 1}
    if {![regexp {Slack Time\s+(-?[0-9.]+)} $rpt -> wns]} {
        return
    }
    vendorlib::log info "$stage WNS [fmt_ns $wns]"
    # deliberate: command-args (fmt_ns takes a value and a digit count)
    vendorlib::log info "$stage WNS [fmt_ns $wns 2 ns]"
    # deliberate: command-args (log takes a level and a message)
    vendorlib::log "timing reported"
}

setMultiCpuUsage -localCpu $cpus
set init_verilog [file join $netlist_dir $design_name.v]
set init_lef_file $lef_files
set init_mmmc_file $mmmc_file
set init_top_cell $design_name
init_design

set die [flowlib::Rect new ${design_name}_die 1200.0 900.0]
$die halo 10.0
vendorlib::log info [$die report]

set area [expr {[flow::blockages] + [flow::io_ring]}]
vendorlib::log info "blockages: [flowlib::util::fmt_um2 $area]"

set_analysis_view -setup [corner_views setup] -hold [corner_views hold]
place_opt_design -out_dir [flowlib::util::stage_dir $run_dir place]
flow::timing_summary place
saveDesign [file join $run_dir place.enc]
