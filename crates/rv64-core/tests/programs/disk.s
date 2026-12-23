# Lee el sector 0 y escribe su primera letra. Luego guarda tres letras en el sector 1, de una en una,
# y escribe la que vuelve a leer cada vez. Espera a cada petición con la interrupción del PLIC.
.equ DISK, 0x10001000
.equ PLIC, 0x0c000000
.equ PLIC_CLAIM, PLIC + 0x200004
.equ DISK_SOURCE, 1
.equ QUEUE_SIZE, 8
.equ READ, 0
.equ WRITE, 1
.equ FLUSH, 4

# Con s1 en los registros del disco.
.macro set offset, value
  li t0, \value
  sw t0, \offset(s1)
.endm

.macro set_address offset, symbol
  la t0, \symbol
  sw t0, \offset(s1)
  srli t0, t0, 32
  sw t0, \offset + 4(s1)
.endm

.section .text.init
.globl _start
_start:
  la sp, stack_top
  li s1, DISK
  lw t0, 0(s1)
  expect t0, 0x74726976, 1
  lw t0, 4(s1)
  expect t0, 2, 2
  lw t0, 8(s1)
  expect t0, 2, 3

  # Despertar al disco: se le ve, hay driver, y se acepta la versión 1 y poder vaciar su caché.
  set 0x70, 0
  set 0x70, 1
  set 0x70, 3
  set 0x24, 0
  set 0x20, 1 << 9
  set 0x24, 1
  set 0x20, 1
  set 0x70, 11
  lw t0, 0x70(s1)
  expect t0, 11, 4
  set 0x30, 0
  set 0x38, QUEUE_SIZE
  set_address 0x80, descriptors
  set_address 0x90, available
  set_address 0xa0, used
  set 0x44, 1
  set 0x70, 15

  li t0, PLIC
  li t1, 1
  sw t1, DISK_SOURCE * 4(t0)
  li t0, PLIC + 0x2000
  li t1, 1 << DISK_SOURCE
  sw t1, 0(t0)
  li t0, PLIC_CLAIM
  sw zero, -4(t0)
  li t0, 1 << 11
  csrw mie, t0

  li a0, READ
  li a1, 0
  la a2, incoming
  call request
  call print

  li s2, 'a'
1:
  la t0, outgoing
  sb s2, 0(t0)
  li a0, WRITE
  li a1, 1
  la a2, outgoing
  call request
  li a0, FLUSH
  li a1, 0
  la a2, outgoing
  call request
  li a0, READ
  li a1, 1
  la a2, incoming
  call request
  call print
  addi s2, s2, 1
  li t0, 'd'
  bne s2, t0, 1b
  pass

print:
  la t0, incoming
  lbu t0, 0(t0)
  li t1, UART
  sb t0, 0(t1)
  ret

# Pide a0 en el sector a1 con los datos en a2, y espera.
request:
  la t0, header
  sw a0, 0(t0)
  sd a1, 8(t0)
  la t1, descriptors
  sd t0, 0(t1)
  li t2, 16
  sw t2, 8(t1)
  li t2, 1 | 1 << 16
  sw t2, 12(t1)
  addi t1, t1, 16
  li t3, FLUSH
  beq a0, t3, 1f
  sd a2, 0(t1)
  li t2, 512
  sw t2, 8(t1)
  # Al leer es el disco quien escribe en la memoria.
  li t2, 1 | 2 << 16
  bnez a0, 2f
  li t2, 3 | 2 << 16
2:
  sw t2, 12(t1)
  addi t1, t1, 16
1:
  la t0, result
  li t2, 0xff
  sb t2, 0(t0)
  sd t0, 0(t1)
  li t2, 1
  sw t2, 8(t1)
  li t2, 2
  sw t2, 12(t1)

  # Todas las peticiones empiezan en el primer descriptor, así que la lista de pendientes es
  # siempre cero y solo cambia cuántas van.
  la t0, available
  lhu t1, 2(t0)
  addi t1, t1, 1
  fence
  sh t1, 2(t0)
  fence
  sw zero, 0x50(s1)
3:
  wfi
  li t2, PLIC_CLAIM
  lw t3, 0(t2)
  beqz t3, 3b
  expect t3, DISK_SOURCE, 5
  lw t4, 0x60(s1)
  sw t4, 0x64(s1)
  sw t3, 0(t2)
  la t0, used
  lhu t4, 2(t0)
  slli t1, t1, 48
  srli t1, t1, 48
  bne t4, t1, 3b
  la t0, result
  lbu t0, 0(t0)
  expect t0, 0, 6
  ret

.bss
.align 4
descriptors: .space 16 * QUEUE_SIZE
available: .space 6 + 2 * QUEUE_SIZE
.align 4
used: .space 6 + 8 * QUEUE_SIZE
.align 4
header: .space 16
result: .space 1
.align 4
incoming: .space 512
outgoing: .space 512
.space 256
stack_top:
