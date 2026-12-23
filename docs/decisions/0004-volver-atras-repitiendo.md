# 0004 — Volver atrás es recuperar una foto y repetir

**Estado:** aceptada (2026-12-23)

## Contexto

La web deja retroceder la máquina. Copiarla entera son 128 MiB, y apuntar lo que deshace cada instrucción frena la ejecución normal, que es donde se pasa casi todo el tiempo.

## Decisión

- `Timeline` hace una foto cada millón de pasos, solo con las páginas de RAM que han cambiado desde la anterior. El bus apunta en cuáles se escribe.
- Lo que llega de fuera (teclas y saltos del reloj) se guarda con su paso.
- Para ir a un paso se recupera la foto anterior y se repite lo que falta.
- Se recuerdan 256 fotos; al pasar de ahí, la más antigua se funde con la siguiente.
- Volver atrás no olvida lo que pasó después hasta que se hace algo distinto.

## Consecuencias

- Retroceder un paso cuesta, como mucho, repetir un millón.
- Con el procesador ocupado se recuerdan unos 256 millones de pasos. Dormida, la máquina apenas da pasos y se recuerda mucho más.
- La salida de la terminal se rehace al repetir, así que también retrocede.
