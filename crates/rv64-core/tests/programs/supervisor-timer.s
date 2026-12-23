# El reloj propio de S (Sstc): M solo lo autoriza y no vuelve a intervenir.
.equ STIMECMP, 0x14d
.equ MENVCFG, 0x30a
.section .text.init
.globl _start
_start:
  la t0, unexpected
  csrw mtvec, t0
  open_memory
  li t0, 1 << 63
  csrw MENVCFG, t0
  csrwi mcounteren, 1 << 1
  li t0, 1 << 5
  csrw mideleg, t0
  li t0, 3 << 11
  csrc mstatus, t0
  li t0, 1 << 11
  csrs mstatus, t0
  la t0, supervisor
  csrw mepc, t0
  mret

supervisor:
  la t0, tick
  csrw stvec, t0
  li s0, 0
  csrr s1, time
  addi s1, s1, 200
  csrw STIMECMP, s1
  li t0, 1 << 5
  csrw sie, t0
1:
  csrci sstatus, 1 << 1
  li t0, 3
  beq s0, t0, 2f
  wfi
  csrsi sstatus, 1 << 1
  j 1b
2:
  # Con el comparador en el futuro no queda nada pendiente.
  csrr t0, sip
  expect t0, 0, 3
  pass

.align 2
tick:
  csrr t0, scause
  li t1, (1 << 63) | 5
  bne t0, t1, unexpected
  csrr t0, time
  sltu t0, t0, s1
  expect t0, 0, 2
  addi s0, s0, 1
  li t0, 3
  li t1, -1
  beq s0, t0, 1f
  addi s1, s1, 200
  mv t1, s1
1:
  csrw STIMECMP, t1
  sret

.align 2
unexpected:
  expect zero, 1, 99
