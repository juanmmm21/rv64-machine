# Lo que comparten los programas de prueba: direcciones y cómo terminar.
.equ UART, 0x10000000
.equ CLINT, 0x02000000
.equ MTIMECMP, CLINT + 0x4000
.equ MTIME, CLINT + 0xbff8
.equ FINISHER, 0x00100000

# Apaga la máquina con éxito. El bucle hace falta en QEMU, que sigue ejecutando un instante.
.macro pass
  li t0, FINISHER
  li t1, 0x5555
  sw t1, 0(t0)
8:
  j 8b
.endm

# Apaga la máquina con un código de fallo si los dos registros no coinciden.
.macro expect actual, expected, code
  li t6, \expected
  beq \actual, t6, 9f
  li t0, FINISHER
  li t1, (\code << 16) | 0x3333
  sw t1, 0(t0)
8:
  j 8b
9:
.endm

# Abre toda la memoria a S y U. Donde hay protección física (QEMU), sin esto no pueden ni leer su
# código; en esta máquina no hay, y escribir en sus registros no hace nada.
.macro open_memory
  li t0, -1
  csrw pmpaddr0, t0
  li t0, 0x1f
  csrw pmpcfg0, t0
.endm
