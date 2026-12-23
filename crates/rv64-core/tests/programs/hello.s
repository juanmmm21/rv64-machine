# Escribe un saludo por el puerto serie y se apaga.
.section .text.init
.globl _start
_start:
  la s0, message
  li s1, UART
1:
  lbu a0, 0(s0)
  beqz a0, 3f
2:
  lbu t0, 5(s1)
  andi t0, t0, 0x20
  beqz t0, 2b
  sb a0, 0(s1)
  addi s0, s0, 1
  j 1b
3:
  pass

.section .rodata
message: .asciz "hello from rv64-machine\n"
