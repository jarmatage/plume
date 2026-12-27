# Formatting and run-directory helpers.
namespace eval flowlib::util {
    namespace export fmt_ns fmt_um2 stage_dir
}

proc flowlib::util::fmt_ns {value {digits 3}} {
    return [format "%.${digits}f ns" $value]
}

proc flowlib::util::fmt_um2 {value} {
    return [format "%.1f um2" $value]
}

proc flowlib::util::stage_dir {run_dir stage} {
    set dir [file join $run_dir $stage]
    file mkdir $dir
    return $dir
}
