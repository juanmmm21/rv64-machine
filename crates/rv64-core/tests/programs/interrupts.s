# Interrupciones: `wfi` duerme hasta el reloj, los vectores saltan a la entrada de su causa y una
# interrupción cedida llega a S y no a M.
.equ INTERRUPT, 1 << 63
.section .text.init
.globl _start
_start:
  la t0, machine_vectors
  ori t0, t0, 1
  csrw mtvec, t0
  open_memory
  li s0, 0

  # Reloj: 50 tics desde ahora.
  li s1, MTIME
  li s2, MTIMECMP
  ld t0, 0(s1)
  addi s3, t0, 50
  sd s3, 0(s2)
  li t0, 1 << 7
  csrw mie, t0
  # Se mira y se duerme con las interrupciones apagadas: si el reloj saltara entre las dos cosas,
  # `wfi` se quedaría esperando un aviso que ya pasó. Despierta igual, y se atiende al encenderlas.
1:
  csrci mstatus, 1 << 3
  bnez s0, 2f
  wfi
  csrsi mstatus, 1 << 3
  j 1b
2:
  expect s0, 7, 1
  ld t0, 0(s1)
  sltu t0, t0, s3
  expect t0, 0, 2

  # Interrupción por software para S, que se queda pendiente hasta bajar a ese modo.
  li t0, 1 << 1
  csrw mideleg, t0
  csrw mie, t0
  csrs mip, t0
  la t0, supervisor_vectors
  ori t0, t0, 1
  csrw stvec, t0
  li t0, 3 << 11
  csrc mstatus, t0
  li t0, (1 << 11) | (1 << 5)
  csrs mstatus, t0
  la t0, supervisor
  csrw mepc, t0
  mret
supervisor:
  # SPIE no manda aquí: hay que encender SIE para que salte.
  expect s0, 7, 3
  csrsi sstatus, 1 << 1
  expect s0, 1, 4
  pass

.align 8
machine_vectors:
  j unexpected
  j unexpected
  j unexpected
  j unexpected
  j unexpected
  j unexpected
  j unexpected
  j timer
timer:
  csrr t0, mcause
  li t1, INTERRUPT | 7
  bne t0, t1, unexpected
  li s0, 7
  li t0, -1
  sd t0, 0(s2)
  mret

.align 8
supervisor_vectors:
  j unexpected
  j software
software:
  csrci sip, 1 << 1
  li s0, 1
  sret

unexpected:
  expect zero, 1, 99
