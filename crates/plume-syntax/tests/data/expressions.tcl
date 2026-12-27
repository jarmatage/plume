set a 3
set b 4
set lst {1 2 3}
expr {$a + $b * 2 - 1}
expr {$a / 2 % 3}
expr {$a ** 2}
expr {-$a + +$b}
expr {!($a == $b)}
expr {~$a & 0xff | 0x10 ^ 3}
expr {$a << 2 >> 1}
expr {$a < $b && $b >= 2 || $a != 1}
expr {$a == $b ? "same" : "different"}
expr {"abc" eq "abd" || "x" ne "y"}
expr {$a in $lst && $b ni $lst}
expr {sqrt($a) + pow($b, 2) + abs(-1) + max($a, $b, 5)}
expr {double($a) / int(2.5) + 1e3 + .5}
expr {[llength $lst] > 2 && $::env(HOME) ne ""}
expr {$a(x) + ${a}}
if {$a > 1
    && $b < 10
    || [string length $lst] == 0} {
    puts yes
}
while {$a < 100 && ($b > 0 || $a == 3)} {
    incr a
}
