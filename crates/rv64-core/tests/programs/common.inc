# Lo que comparten los programas de prueba: direcciones y cómo terminar.
.equ UART, 0x10000000
.equ CLINT, 0x02000000
.equ MTIMECMP, CLINT + 0x4000
.equ MTIME, CLINT + 0xbff8
.equ FINISHER, 0x00100000

# Apaga la máquina con éxito.
.macro pass
  li t0, FINISHER
  li t1, 0x5555
  sw t1, 0(t0)
.endm

# Apaga la máquina con un código de fallo si los dos registros no coinciden.
.macro expect actual, expected, code
  li t6, \expected
  beq \actual, t6, 9f
  li t0, FINISHER
  li t1, (\code << 16) | 0x3333
  sw t1, 0(t0)
9:
.endm
