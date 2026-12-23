# Recorre los tres modos: M cede traps a S, S enciende Sv39 y baja a U, y se comprueba qué queda
# apuntado en cada entrada (de qué modo se viene, causa, dirección) y qué se restaura al volver.
.equ SSTATUS_SPP, 1 << 8
.equ SSTATUS_SPIE, 1 << 5
.equ SSTATUS_SIE, 1 << 1
.section .text.init
.globl _start
_start:
  la t0, machine_trap
  csrw mtvec, t0
  open_memory
  # A S van: breakpoint (3), llamada desde U (8) y los fallos de página (12, 13 y 15).
  li t0, (1 << 3) | (1 << 8) | (1 << 12) | (1 << 13) | (1 << 15)
  csrw medeleg, t0
  li t0, 3 << 11
  csrc mstatus, t0
  li t0, 1 << 11
  csrs mstatus, t0
  la t0, supervisor
  csrw mepc, t0
  mret

supervisor:
  la t0, supervisor_trap
  csrw stvec, t0
  # Identidad para el núcleo (página de 1 GiB) y para el dispositivo de apagado, y una página de
  # 4 KiB para el usuario en 0x1000.
  la t0, root
  li t1, (0x80000 << 10) | 0xcf
  sd t1, 16(t0)
  la t1, middle
  srli t1, t1, 2
  ori t1, t1, 1
  sd t1, 0(t0)
  la t0, middle
  la t1, leaf
  srli t1, t1, 2
  ori t1, t1, 1
  sd t1, 0(t0)
  la t0, leaf
  la t1, user_code
  srli t1, t1, 2
  ori t1, t1, 0x1b
  sd t1, 8(t0)
  li t1, (0x100 << 10) | 0xc7
  li t2, 0x100 * 8
  add t0, t0, t2
  sd t1, 0(t0)
  la t0, root
  srli t0, t0, 12
  li t1, 8 << 60
  or t0, t0, t1
  csrw satp, t0
  sfence.vma

  # Trap desde el propio S, con las interrupciones encendidas.
  csrsi sstatus, SSTATUS_SIE
  li s0, 1
in_supervisor:
  ebreak
  csrr t2, sstatus
  andi t2, t2, SSTATUS_SIE
  expect t2, SSTATUS_SIE, 1
  csrci sstatus, SSTATUS_SIE

  # A modo usuario.
  li t0, SSTATUS_SPP
  csrc sstatus, t0
  li t0, 0x1000
  csrw sepc, t0
  li s0, 2
  sret

.align 2
supervisor_trap:
  csrr s1, scause
  csrr s2, sstatus
  csrr s3, sepc
  li t0, 1
  bne s0, t0, from_user
  expect s1, 3, 10
  andi t0, s2, SSTATUS_SPP
  expect t0, SSTATUS_SPP, 11
  andi t0, s2, SSTATUS_SPIE
  expect t0, SSTATUS_SPIE, 12
  andi t0, s2, SSTATUS_SIE
  expect t0, 0, 13
  la t0, in_supervisor
  sub t0, t0, s3
  expect t0, 0, 14
  addi s3, s3, 4
  csrw sepc, s3
  sret

from_user:
  andi t0, s2, SSTATUS_SPP
  expect t0, 0, 20
  li t0, 3
  beq s0, t0, page_fault
  # Primera entrada: la llamada al sistema, con su argumento.
  expect s1, 8, 21
  expect s3, 0x1002, 22
  expect a0, 21, 23
  li s0, 3
  addi s3, s3, 4
  csrw sepc, s3
  sret

page_fault:
  # Segunda: el usuario ha intentado leer la memoria del núcleo.
  expect s1, 13, 30
  csrr t0, stval
  srli t0, t0, 31
  expect t0, 1, 31
  # Una llamada desde S no está cedida: la atiende M.
  li s0, 4
  ecall

.align 2
machine_trap:
  csrr t2, mcause
  expect t2, 9, 40
  csrr t2, mstatus
  srli t2, t2, 11
  andi t2, t2, 3
  expect t2, 1, 41
  expect s0, 4, 42
  pass

.section .text.user, "ax"
.align 12
user_code:
.option push
.option rvc
  c.li a0, 21
.option pop
  ecall
  # Dirección del núcleo: mapeada, pero no para el usuario.
  li t0, 1
  slli t0, t0, 31
  ld t0, 0(t0)

.section .bss
.align 12
root: .zero 4096
middle: .zero 4096
leaf: .zero 4096
