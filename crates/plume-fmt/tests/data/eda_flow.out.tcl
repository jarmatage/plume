#!/usr/bin/env tclsh
# Place-and-route flow for the top block.
#   Run with:  innovus -init eda_flow.tcl


set DESIGN top_core
set FLOW_DIR [file dirname [info script]]
set corners {ss_0p72v_125c   tt_0p80v_25c ff_0p88v_m40c}

proc log_step {msg} {
    puts "\[[clock format [clock seconds] -format %H:%M:%S]\] $msg"
}

proc load_corner {corner} {
    global FLOW_DIR
    set lib_file [file join $FLOW_DIR libs ${corner}.lib]
    if {![file exists $lib_file]} {
        log_step "missing library for $corner"
        return 0
    }
    read_lib -corner $corner $lib_file ;# library per corner
    return 1
}

foreach corner $corners {
    if {[load_corner $corner] == 0} {
        continue
    } elseif {[string match ss_* $corner]} {
        set setup_corner $corner
    } else {
        lappend hold_corners $corner
    }
}

# Floorplan: the aspect ratio and core utilisation are hand tuned.
floorPlan -site core_site \
    -r 1.0 0.70 \
    10 10 10 10

set_db place_global_timing_driven true
set_db place_global_cong_effort high

if {[catch {place_opt_design -out_dir reports/place} err]} {
    log_step "placement failed: $err"
    exit 1
}

switch -glob -- $setup_corner {
    ss_* {
        set_db opt_setup_target_slack 0.02
    }
    tt_* -
    ff_* {set_db opt_setup_target_slack 0.0}
    default {
        log_step "unknown corner $setup_corner"
    }
}

# A vendor wrapper: plume does not know it, so its body stays as written.
with_timing_mode setup {
  report_timing -max_paths 10   -nworst 2
     report_qor
}

ccopt_design -cts \
    -outDir reports/cts
route_design -global_detail
write_db ${DESIGN}_routed.enc
