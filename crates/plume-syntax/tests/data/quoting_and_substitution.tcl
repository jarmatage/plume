set a(b) 1
set opts {-verbose 1 -effort high}
set "x y" hello
puts $a(b)
puts ${x y}
puts "$a(b) and ${x y}"
puts "nested [string length [lindex $opts 0]] inside"
puts "tab\there\nnewline \$notvar \[notcmd\]"
puts "hex \x41 unicode \u00e9 octal \101"
puts {literal $a(b) [not run] \n stays}
create_cell {*}$opts top
list {*}$opts {*}{a b c}
set idx 2
puts "item: $a($idx) end"
puts [format "%s-%s" $a(b) [lindex $opts end]]
puts "a\
      continued string"
set path "dir/[file tail $x]/out"
