puts "before"
puts "abc"def
set x 1
expr {1 +}
puts "after"
proc broken {x} {
    puts $x
