# Dumps the Tcl 8.6 command list that plume's bundled signatures must cover.
#
#     tclsh8.6 scripts/tcl86-commands.tcl > crates/plume-signatures/tests/data/tcl86-commands.txt
#
# Each output line is "<group> <command path>": the command name without a
# leading "::", then any subcommand words. Lines are sorted. Groups:
#
#   core       global commands with no subcommands, and the global library
#              procs of auto_index
#   ensembles  global commands with subcommands, one line per subcommand
#              path; also tcl::prefix and the public tcl::tm commands
#   tcloo      oo::*, oo::define::*, oo::objdefine::*
#   packages   the exported commands of the packages bundled with Tcl
#   math       tcl::mathop::* and tcl::mathfunc::*
#
# Subcommand paths recurse only through real ensembles (binary encode hex,
# info class call). A non-ensemble command's subcommands come from its
# "bad option" error, one level deep: deeper keywords such as
# "trace add variable" aren't listed.
#
# Run it by hand when the Tcl version changes; the tests read the checked-in
# output and never need tclsh.

package require Tcl 8.6

# The built-in global commands, taken before this script defines its own.
set builtins [info commands ::*]
set lines {}
proc emit {group path} {
    lappend ::lines "$group [join $path " "]"
}

proc strip {name} {
    string range $name 2 end
}

# Subcommand paths of a real ensemble, following subcommands that are
# themselves ensembles (binary encode, info class, ...).
proc ensemble_paths {cmd path} {
    set config [namespace ensemble configure $cmd]
    set map [dict get $config -map]
    set subs [dict get $config -subcommands]
    if {![llength $subs]} {
        set subs [dict keys $map]
    }
    if {![llength $subs]} {
        # An ensemble of exported commands.
        set ns [dict get $config -namespace]
        foreach pattern [namespace eval $ns {namespace export}] {
            foreach c [info commands ${ns}::$pattern] {
                lappend subs [namespace tail $c]
            }
        }
    }
    set out {}
    foreach sub [lsort -unique $subs] {
        if {[dict exists $map $sub]} {
            set target [lindex [dict get $map $sub] 0]
        } else {
            set target [dict get $config -namespace]::$sub
        }
        set target [namespace eval [dict get $config -namespace] \
            [list ::namespace which -command $target]]
        if {$target ne "" && [namespace ensemble exists $target]} {
            lappend out {*}[ensemble_paths $target [list {*}$path $sub]]
        } else {
            lappend out [list {*}$path $sub]
        }
    }
    return $out
}

# Commands that are never probed with a NUL argument, because calling them
# blocks, does I/O, runs a process, or only works inside a coroutine or
# proc. None of them has subcommands.
set noprobe {
    auto_mkindex auto_mkindex_old cd exec exit gets load open pkg_mkIndex
    puts read socket source tailcall tclLog timerate unknown vwait yield
    yieldto
}
# Commands whose NUL error names an optional keyword argument, not a
# subcommand: "update ?idletasks?" is valid without it.
set notsubcommands {update}

# The subcommands named by "<cmd> \x00"'s "bad option ...: must be ..."
# error, or {} when the command doesn't report one. Each probe runs in a
# fresh child interpreter so its side effects don't leak.
proc probe_subcommands {name} {
    set i [interp create]
    set code [catch {$i eval [list $name \x00]} msg]
    interp delete $i
    set re {^(?:bad|unknown or ambiguous) (?:option|argument|command|subcommand) "\x00": must be (.*)$}
    if {!$code || ![regexp $re $msg -> choices]} {
        return {}
    }
    set out {}
    foreach choice [split [string map {", or " ", " " or " ", "} $choices] ,] {
        set choice [string trim $choice]
        # "after" also accepts "an integer", which isn't a subcommand.
        # Names may contain digits (zlib adler32, crc32).
        if {[regexp {^[a-z][a-z0-9]*$} $choice]} {
            lappend out $choice
        }
    }
    return $out
}

# Global commands: the built-ins plus the library procs that auto_index
# knows about, loaded so they can be probed.
auto_load_index
set globals {}
foreach c $builtins {
    lappend globals [strip $c]
}
foreach name [array names auto_index] {
    if {[string first :: $name] < 0} {
        lappend globals $name
    }
}
set globals [lsort -unique $globals]

foreach name $globals {
    if {[namespace ensemble exists ::$name]} {
        foreach path [ensemble_paths ::$name [list $name]] {
            emit ensembles $path
        }
        continue
    }
    set subs {}
    if {$name ni $noprobe && $name ni $notsubcommands} {
        set subs [probe_subcommands $name]
    }
    if {[llength $subs]} {
        foreach sub $subs {
            emit ensembles [list $name $sub]
        }
    } else {
        emit core [list $name]
    }
}

# tcl::prefix, and the public tcl::tm commands (lower-case names).
foreach path [ensemble_paths ::tcl::prefix [list tcl::prefix]] {
    emit ensembles $path
}
auto_load ::tcl::tm::path
foreach c [info commands ::tcl::tm::*] {
    if {![string is lower [string index [namespace tail $c] 0]]} {
        continue
    }
    if {[namespace ensemble exists $c]} {
        foreach path [ensemble_paths $c [list [strip $c]]] {
            emit ensembles $path
        }
    } else {
        emit ensembles [list [strip $c]]
    }
}

# TclOO, minus its internals.
foreach c [info commands ::oo::*] {
    if {[regexp {^::oo::(Obj[0-9]+|Helpers|Info.*|Slot|UnknownDefinition)$} $c]} {
        continue
    }
    emit tcloo [list [strip $c]]
}
foreach c [concat [info commands ::oo::define::*] [info commands ::oo::objdefine::*]] {
    emit tcloo [list [strip $c]]
}

# The packages bundled with Tcl: each namespace's exported commands. A
# namespace that exports nothing (platform, platform::shell) contributes its
# lower-case commands, its public API by convention.
foreach {pkg ns} {
    http ::http
    msgcat ::msgcat
    tcltest ::tcltest
    platform ::platform
    platform::shell ::platform::shell
    opt ::tcl
} {
    package require $pkg
    set cmds {}
    set patterns [namespace eval $ns {namespace export}]
    if {[llength $patterns]} {
        foreach pattern $patterns {
            lappend cmds {*}[info commands ${ns}::$pattern]
        }
    } else {
        foreach c [info commands ${ns}::*] {
            if {[string is lower [string index [namespace tail $c] 0]]} {
                lappend cmds $c
            }
        }
    }
    foreach c [lsort -unique $cmds] {
        # opt's namespace is ::tcl, which also exports the prefix ensemble.
        if {$c eq "::tcl::prefix"} {
            continue
        }
        emit packages [list [strip $c]]
    }
}

# Math operators and functions.
foreach c [concat [info commands ::tcl::mathop::*] [info commands ::tcl::mathfunc::*]] {
    emit math [list [strip $c]]
}

puts [join [lsort -unique $lines] \n]
