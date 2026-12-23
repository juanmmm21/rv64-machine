# Repite lo que se teclea sin sondear: duerme hasta que el PLIC avisa de que hay algo en el puerto
# serie. Termina con un punto.
.equ PLIC, 0x0c000000
.equ PLIC_CLAIM, PLIC + 0x200004
.equ UART_SOURCE, 10
.section .text.init
.globl _start
_start:
  la t0, received
  csrw mtvec, t0
  li s0, 0
  li s1, UART
  li s2, PLIC_CLAIM
  li t0, 1
  sb t0, 1(s1)
  li t1, PLIC
  sw t0, UART_SOURCE * 4(t1)
  li t1, PLIC + 0x2000
  li t2, 1 << UART_SOURCE
  sw t2, 0(t1)
  # El umbral va el último: QEMU no revisa lo pendiente al habilitar una fuente, y una tecla
  # anterior a este punto se quedaría sin avisar.
  sw zero, -4(s2)
  li t0, 1 << 11
  csrw mie, t0
1:
  csrci mstatus, 1 << 3
  bnez s0, 2f
  wfi
  csrsi mstatus, 1 << 3
  j 1b
2:
  pass

.align 2
received:
  csrr t0, mcause
  li t1, (1 << 63) | 11
  beq t0, t1, 1f
  expect zero, 1, 1
1:
  lw s3, 0(s2)
  expect s3, UART_SOURCE, 2
  # Reclamada la única que había, no queda otra.
  lw t0, 0(s2)
  expect t0, 0, 3
2:
  lbu t0, 5(s1)
  andi t0, t0, 1
  beqz t0, 3f
  lbu a0, 0(s1)
  li t1, '.'
  beq a0, t1, 4f
  sb a0, 0(s1)
  j 2b
4:
  li s0, 1
3:
  sw s3, 0(s2)
  mret
