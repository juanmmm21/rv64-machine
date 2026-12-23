# 0005 — El disco es virtio y puede perder lo que no se ha vaciado

**Estado:** aceptada (2026-12-23)

## Contexto

El sistema necesita un disco, y Vitrine quiere enseñar qué pasa si se va la luz a mitad de una escritura. La placa `virt` de QEMU trae ranuras virtio por MMIO.

## Decisión

- Un dispositivo de bloques virtio 1.2 en la primera ranura, con una sola cola. Sin el modo heredado: en QEMU hay que pedirlo con `-global virtio-mmio.force-legacy=false`.
- Cada petición se atiende entera en el momento del aviso. No hay hilos ni esperas, y el tiempo sigue saliendo solo de lo ejecutado (ADR 0003).
- Las escrituras se quedan en la caché del disco hasta que el driver pide vaciarla. Se guarda lo que había antes en cada sector, y `after_power_cut` lo devuelve a su sitio.
- El contenido del disco entra en las fotos de `Timeline`, página a página, igual que la RAM.

## Consecuencias

- El mismo driver sirve aquí y en QEMU.
- Un corte de corriente pierde aquí todo lo que no se vació. Un disco de verdad puede guardar una parte y en otro orden: eso lo prueba el sistema de ficheros por su cuenta.
- El disco es rápido de más. Un núcleo que espere sondeando no nota la diferencia.
