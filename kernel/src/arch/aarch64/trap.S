.section .text.test_trap,"ax"
.global trigger_test_brk
.global test_brk_site
.type trigger_test_brk,%function
trigger_test_brk:
test_brk_site:
    brk #0x42
1:  wfi
    b 1b
.size trigger_test_brk, .-trigger_test_brk
