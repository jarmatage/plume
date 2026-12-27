#!/bin/sh
# Writes the large workspaces that `plume check` is timed on, by hand:
#
#   sh scripts/large-tree.sh OUT [TCL_DIR]
#
# OUT/eda is shaped like an EDA project: run.tcl sources 50 flow scripts,
# each of which sources 3 of 150 more; beside them are 3,000 constraint
# files of 300 commands and one of about 27 MB. It is 3,202 files, 75 MB.
# Time `plume check flow/step_5.tcl` and `plume check flow run.tcl` there.
#
# With TCL_DIR (a Tcl library, such as /usr/share/tcltk), OUT/packages holds
# four copies of it. Time `plume check copy1/tcllib2.0/md5/md5.tcl` there.
#
# OUT/eda and OUT/packages must not exist yet.
set -eu

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
    echo "usage: $0 OUT [TCL_DIR]" >&2
    exit 2
fi
out=$1
mkdir -p "$out"
mkdir "$out/eda"
mkdir "$out/eda/flow" "$out/eda/constraints" "$out/eda/netlist"

awk -v dir="$out/eda" '
# `count` constraint commands, different in each file.
function constraints(file, count, seed,    i, n) {
    for (i = 0; i < count; i++) {
        n = (seed + i) % 1000
        if (i % 4 == 3)
            printf "set_clock_latency -source 0.25 [get_clocks c%d]\n", n > file
        else if (i % 4 == 0)
            printf "create_clock -name c%d -period 2.5 [get_ports k%d]\n", n, n > file
        else if (i % 4 == 1)
            printf "set_input_delay 0.4 -clock c%d [get_ports d%d]\n", n, n > file
        else
            printf "set_false_path -from [get_pins u%d/q] -to [get_pins v%d]\n", n, n > file
    }
    close(file)
}
function source_line(file, name) {
    printf "source [file join [file dirname [info script]] %s]\n", name > file
}
BEGIN {
    run = dir "/run.tcl"
    for (s = 0; s < 200; s++) {
        file = dir "/flow/step_" s ".tcl"
        if (s < 50) {
            source_line(run, "flow step_" s ".tcl")
            for (k = 0; k < 3; k++)
                source_line(file, "step_" (50 + 3 * s + k) ".tcl")
        }
        printf "set ::step_%d_done 0\n", s > file
        for (p = 0; p < 10; p++)
            printf "proc step_%d_%d {design {effort high}} {\n    set report \"$design.$effort\"\n    puts $report\n    return $report\n}\n", s, p > file
        printf "step_%d_0 top\n", s > file
        close(file)
    }
    close(run)
    for (f = 0; f < 3000; f++)
        constraints(dir "/constraints/c_" f ".sdc", 300, 300 * f)
    constraints(dir "/netlist/all.sdc", 515000, 0)
}
'

if [ $# -eq 2 ]; then
    mkdir "$out/packages"
    for n in 1 2 3 4; do
        cp -R "$2" "$out/packages/copy$n"
    done
fi
