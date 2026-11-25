.section .text.start
.globl _start
_start:
  li sp, 0x80100000
  call test_main
  li t0, 0x100000
  slli a0, a0, 16
  li t1, 0x3333
  or a0, a0, t1
1: sw a0, 0(t0)
2: j 2b
