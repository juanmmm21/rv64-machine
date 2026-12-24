# Manda una trama a todo el mundo cada 10 ms hasta que le llega otra, y escribe lo que trae. Antes de
# apagarse manda una más, por si quien la espera ha llegado después.
.equ NETWORK, 0x10002000
.equ PLIC, 0x0c000000
.equ PLIC_CLAIM, PLIC + 0x200004
.equ NETWORK_SOURCE, 2
.equ QUEUE_SIZE, 8
.equ TICKS, 100000
.equ FRAME, 60
.equ ROOM, 12 + 1514

# Con s1 en los registros de la tarjeta.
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
  li s1, NETWORK
  lw t0, 0(s1)
  expect t0, 0x74726976, 1
  lw t0, 4(s1)
  expect t0, 2, 2
  lw t0, 8(s1)
  expect t0, 1, 3

  # Se acepta la versión 1 y que la tarjeta diga su dirección.
  set 0x70, 0
  set 0x70, 1
  set 0x70, 3
  set 0x24, 0
  set 0x20, 1 << 5
  set 0x24, 1
  set 0x20, 1
  set 0x70, 11
  lw t0, 0x70(s1)
  expect t0, 11, 4
  set 0x30, 0
  set 0x38, QUEUE_SIZE
  set_address 0x80, receive_descriptors
  set_address 0x90, receive_available
  set_address 0xa0, receive_used
  set 0x44, 1
  set 0x30, 1
  set 0x38, QUEUE_SIZE
  set_address 0x80, send_descriptors
  set_address 0x90, send_available
  set_address 0xa0, send_used
  set 0x44, 1
  set 0x70, 15

  # El sitio para lo que llegue.
  la t0, receive_descriptors
  la t1, incoming
  sd t1, 0(t0)
  li t1, ROOM
  sw t1, 8(t0)
  li t1, 2
  sw t1, 12(t0)
  la t0, receive_available
  li t1, 1
  fence
  sh t1, 2(t0)
  fence
  set 0x50, 0

  # El remitente lo sabe la tarjeta.
  la t2, outgoing + 12 + 6
  li t1, 0
1:
  add t3, s1, t1
  lbu t4, 0x100(t3)
  add t3, t2, t1
  sb t4, 0(t3)
  addi t1, t1, 1
  li t3, 6
  bne t1, t3, 1b
  la t0, send_descriptors
  la t1, outgoing
  sd t1, 0(t0)
  li t1, 12 + FRAME
  sw t1, 8(t0)
  sw zero, 12(t0)
  # De lo mandado no hace falta aviso.
  la t0, send_available
  li t1, 1
  sh t1, 0(t0)

  li t0, PLIC
  li t1, 1
  sw t1, NETWORK_SOURCE * 4(t0)
  li t0, PLIC + 0x2000
  li t1, 1 << NETWORK_SOURCE
  sw t1, 0(t0)
  li t0, PLIC_CLAIM
  sw zero, -4(t0)
  li t0, 1 << 11 | 1 << 7
  csrw mie, t0

2:
  call send
  li t0, MTIME
  ld t1, 0(t0)
  li t2, TICKS
  add t1, t1, t2
  li t0, MTIMECMP
  sd t1, 0(t0)
3:
  wfi
  la t0, receive_used
  lhu t1, 2(t0)
  bnez t1, 4f
  csrr t0, mip
  andi t0, t0, 1 << 7
  bnez t0, 2b
  j 3b

4:
  fence
  li t2, PLIC_CLAIM
  lw t3, 0(t2)
  expect t3, NETWORK_SOURCE, 5
  la t0, receive_used
  lw t1, 8(t0)
  expect t1, 12 + FRAME, 6
  call send
  la t0, incoming + 12 + 14
  li t1, UART
5:
  lbu t2, 0(t0)
  beqz t2, 6f
  sb t2, 0(t1)
  addi t0, t0, 1
  j 5b
6:
  pass

send:
  la t0, send_available
  lhu t1, 2(t0)
  addi t1, t1, 1
  fence
  sh t1, 2(t0)
  fence
  set 0x50, 1
  # Se espera a que salga: el siguiente envío usa la misma trama.
  la t0, send_used
7:
  lhu t2, 2(t0)
  bne t2, t1, 7b
  ret

.data
.align 4
# La cabecera de virtio, a quién (a todos), de quién, un tipo para experimentos y el texto.
outgoing:
  .space 12
  .byte 0xff, 0xff, 0xff, 0xff, 0xff, 0xff
  .space 6
  .byte 0x88, 0xb5
  .asciz "hola por el cable"
  .space FRAME

.bss
.align 4
receive_descriptors: .space 16 * QUEUE_SIZE
receive_available: .space 6 + 2 * QUEUE_SIZE
.align 4
receive_used: .space 6 + 8 * QUEUE_SIZE
.align 4
send_descriptors: .space 16 * QUEUE_SIZE
send_available: .space 6 + 2 * QUEUE_SIZE
.align 4
send_used: .space 6 + 8 * QUEUE_SIZE
.align 4
incoming: .space ROOM
.space 256
stack_top:
