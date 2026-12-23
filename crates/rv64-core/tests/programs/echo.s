# Repite cada byte que llega por el puerto serie hasta encontrar un punto.
.section .text.init
.globl _start
_start:
  li s1, UART
1:
  lbu t0, 5(s1)
  andi t0, t0, 1
  beqz t0, 1b
  lbu a0, 0(s1)
  li t1, '.'
  beq a0, t1, 2f
  sb a0, 0(s1)
  j 1b
2:
  pass
