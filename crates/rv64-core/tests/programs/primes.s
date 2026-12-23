# Criba de Eratóstenes hasta un millón, cuatro veces: carga para medir la velocidad.
.equ LIMIT, 1000000
.section .text.init
.globl _start
_start:
  li s5, 4
again:
  la s0, sieve
  li s1, LIMIT
  mv t0, s0
  add t1, s0, s1
1:
  sb zero, 0(t0)
  addi t0, t0, 1
  bltu t0, t1, 1b
  li s2, 2
  li s3, 0
2:
  add t0, s0, s2
  lbu t1, 0(t0)
  bnez t1, 4f
  addi s3, s3, 1
  mul t2, s2, s2
  bgeu t2, s1, 4f
  li t3, 1
3:
  add t0, s0, t2
  sb t3, 0(t0)
  add t2, t2, s2
  bltu t2, s1, 3b
4:
  addi s2, s2, 1
  bltu s2, s1, 2b
  expect s3, 78498, 1
  addi s5, s5, -1
  bnez s5, again
  pass
.section .bss
sieve: .zero LIMIT
