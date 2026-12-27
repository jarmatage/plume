# Place-and-route flow for one block. Every "deliberate:" comment marks a
# mistake the snapshot next to this file must report.

namespace eval ::pnr {
    variable block "cpu_core"
    variable run_dir "./runs/cpu_core"
    variable corners {ss_0p72v_125c tt_0p80v_25c ff_0p88v_m40c}
}

proc ::pnr::log {level msg} {
    puts "\[[clock format [clock seconds] -format %T]\] $level: $msg"
}

proc ::pnr::stage_dir {stage} {
    variable run_dir
    set dir [file join $run_dir $stage]
    file mkdir $dir
    return $dir
}

# The flops under a hierarchy, by name.
proc ::pnr::flop_names {hier} {
    set names {}
    foreach_in_collection cell [get_cells -hierarchical \
            -filter "is_sequential == true" $hier/*] {
        lappend names [get_object_name $cell]
    }
    # deliberate: missing-dollar
    ::pnr::log INFO "[llength names] flops under $hier"
    # deliberate: abbreviated-name
    return [lsort -dict $names]
}

proc ::pnr::place {args} {
    variable block
    parse_proc_arguments -args $args opts
    set effort [expr {[info exists opts(-effort)] ? $opts(-effort) : "high"}]
    setPlaceMode -place_global_timing_effort $effort \
        -place_global_cong_effort auto \
        -place_global_place_io_pins true
    place_opt_design -out_dir [::pnr::stage_dir place] -prefix place
    # deliberate: unused-variable
    set started [clock seconds]
    redirect -variable summary {report_design -physical}
    if {[regexp {Core Utilization\s*:\s*([0-9.]+)} $summary -> util]} {
        ::pnr::log INFO "$block utilization $util%"
    }
    return $summary
}
define_proc_attributes ::pnr::place \
    -info "place the block" \
    -define_args {{-effort "placement effort" effort string optional}}

proc ::pnr::report_corners {stage mode} {
    variable corners
    set dir [::pnr::stage_dir $stage]
    set worst [dict create]
    foreach corner $corners {
        report_timing -late -max_paths 50 -nworst 1 \
            -path_type full_clock -view ${corner}_$mode \
            > [file join $dir $corner.tarpt]
        redirect -variable text {report_timing -max_paths 1 -view ${corner}_$mode}
        # deliberate: string-compare-op
        if {$mode == "setup" && [regexp {Slack:=\s*(-?[0-9.]+)} $text -> wns]} {
            dict set worst $corner $wns
            # deliberate: redundant-expr
            if {[expr {abs($wns)}] > 0.05} {::pnr::log WARN "$corner: WNS $wns"}
        }
    }
    dict for {corner wns} $worst {
        puts [format "%-16s %8.3f" $corner $wns]
    }
    # deliberate: trailing-whitespace
    return $dir 
}

proc ::pnr::optimize {mode used total} {
    # deliberate: unbraced-expr
    ::pnr::log INFO "utilization [expr $used * 100.0 / $total]%"
    set opts [list -drv -incr]
    # deliberate: eval-concat
    eval optDesign -postRoute -$mode $opts
    set on_fail {::pnr::log ERROR "optimization failed"}
    # deliberate: dynamic-code
    if {[llength [get_db markers]] > 0} $on_fail
    # deliberate: unbraced-body
    catch "report_power -outfile power_$mode.rpt" msg
    return $msg
}

proc ::pnr::write_reports {mode} {
    set dir [::pnr::stage_dir reports]
    # deliberate: unknown-variable (the stage was never passed in)
    report_timing -max_paths 10 > [file join $dir ${stage}_$mode.tarpt]
    try {
        report_constraint -all_violators > [file join $dir ${mode}_viol.rpt]
    } on error {err} {
        ::pnr::log ERROR $err
    }
    # deliberate: suspicious-switch (the "others" arm)
    switch -- $mode {
        setup {set_interactive_constraint_modes func_setup}
        others {set_interactive_constraint_modes func_hold}
    }
    # deliberate: command-args
    return [string range $dir 0]
}

::pnr::place -effort medium
::pnr::report_corners place setup
::pnr::optimize setup 1200 5000
::pnr::write_reports setup
# deliberate: line-length
::pnr::log INFO "flow finished for [set ::pnr::block] with reports in [::pnr::stage_dir reports] at last"
# deliberate: trailing-whitespace (an escaped space, not a continuation)
report_timing -late -max_paths 10 \ 
    -view ss_0p72v_125c_setup
# deliberate: syntax-error
puts "done"x
