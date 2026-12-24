# 0006 — La red es un cable que no sabe a dónde va

**Estado:** aceptada (2026-12-24)

## Contexto

Dos ordenadores tienen que poder hablarse: dos pestañas del navegador, dos procesos `rv64`, o uno y QEMU. Y la máquina tiene que seguir siendo determinista (ADR 0003) y volver atrás (ADR 0004).

## Decisión

- Una tarjeta virtio 1.2 en la segunda ranura de la placa, con dos colas y su dirección MAC. Lo que comparte con el disco está en `virtio.rs`.
- La tarjeta no conoce la red. Quien usa la máquina recoge las tramas que salen y mete las que llegan. Una trama que llega es una entrada de fuera, como una tecla: se apunta y se repite al volver atrás.
- Al repetir el pasado no sale nada por el cable. Lo que ya se mandó, mandado está.
- Si el sistema no tiene sitio para lo que llega, esperan hasta 64 tramas y las demás se pierden. Una red de verdad también pierde cosas, y arreglarlo es trabajo de TCP.
- `rv64 --network` lleva cada trama en un datagrama UDP, el mismo formato que la red `dgram` de QEMU.

## Consecuencias

- Una máquina que vuelve atrás no hace volver a la otra. Sus conexiones dejan de cuadrar, y se rompen o se recuperan como lo harían tras un corte.
- `compare-with-qemu.sh` comprueba que las dos máquinas se oyen por la red, no solo que hacen lo mismo por separado.
