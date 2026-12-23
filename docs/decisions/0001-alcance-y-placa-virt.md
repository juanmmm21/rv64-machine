# 0001 — Una máquina RV64IMAC con el mapa de la placa `virt` de QEMU

**Estado:** aceptada (2026-12-23)

## Contexto

Vitrine es un ordenador que arranca en el navegador. Hace falta una máquina capaz de ejecutar un sistema operativo, y rvscope no sirve para eso: enseña el procesador ciclo a ciclo y no tiene modos de privilegio, interrupciones ni memoria virtual.

## Decisión

- Máquina nueva, de un solo hart: RV64IMAC, Zicsr y Zifencei, modos M, S y U, y Sv39.
- Las direcciones de los dispositivos son las de la placa `virt` de QEMU: UART 16550, CLINT y dispositivo de apagado.
- Sin coma flotante. El núcleo y sus programas se compilan sin ella.
- Sin protección física de memoria (PMP). Es opcional, y sus registros se leen como cero.

## Consecuencias

- El mismo núcleo arranca aquí y en QEMU: si algo falla solo en un sitio, se sabe de quién es la culpa.
- El test oficial `rv64mi-pmpaddr` da por hecho que hay PMP y queda fuera. Los demás de las seis familias se pasan todos.
