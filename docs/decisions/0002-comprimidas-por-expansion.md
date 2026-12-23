# 0002 — Las instrucciones comprimidas se expanden, y rvscope hace de árbitro

**Estado:** aceptada (2026-12-23)

## Contexto

La idea inicial era usar `rv-isa`, el decodificador de rvscope. Pero ese decodificador está hecho para enseñar: busca en una tabla con descripciones y rechaza los HINT, que una máquina real ejecuta sin efecto. Tampoco conoce las atómicas ni las privilegiadas.

## Decisión

- Decodificador propio y directo. Cada instrucción de 16 bits se expande a la de 32 que abrevia y el resto de la máquina solo conoce esa.
- `rv-isa` se queda como dependencia de desarrollo, fijada a un commit: un test compara las 49.152 codificaciones comprimidas posibles entre los dos.

## Consecuencias

- Dos implementaciones escritas por separado tienen que coincidir, que vale más que una sola probada con ejemplos.
- La máquina no depende de rvscope para compilar, solo para sus tests.
