# 0003 — El tiempo sale de lo ejecutado, no del reloj del anfitrión

**Estado:** aceptada (2026-12-23)

## Contexto

Vitrine quiere enseñar la máquina por dentro: pausar, avanzar paso a paso y volver atrás. Si `mtime` siguiera al reloj real, dos ejecuciones iguales repartirían el procesador de forma distinta y volver atrás no sería exacto.

## Decisión

- `mtime` avanza un tic cada diez pasos del hart.
- La máquina no lee relojes, no usa hilos y se puede clonar entera.
- Cuando el hart duerme en `wfi`, `run` vuelve con `Stop::Waiting` y decide quien la usa: esperar de verdad, meter entrada o adelantar el reloj con `skip_to_timer`.

## Consecuencias

- La misma entrada en el mismo paso da siempre la misma ejecución: una copia más las entradas apuntadas bastan para volver atrás.
- Un segundo de la máquina no dura un segundo. La web tendrá que ajustar el ritmo si quiere un reloj de pared.
