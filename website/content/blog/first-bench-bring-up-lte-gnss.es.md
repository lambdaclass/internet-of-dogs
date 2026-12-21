+++
title = "Primera puesta en marcha en banco: registro en LTE Cat-M1 y posición GNSS al aire libre en la LILYGO T-SIM7080G-S3"
description = "El firmware del collar en Rust empezó a correr en hardware real. En dos días de pruebas en banco sobre una LILYGO T-SIM7080G-S3, pasó sus autotests en el dispositivo, se registró en LTE Cat-M1 y obtuvo su primera posición GNSS al aire libre. Las pruebas también detectaron dos suposiciones equivocadas."
date = 2026-12-20
[taxonomies]
tags = ["hardware", "firmware", "rust", "puesta-en-marcha"]
+++

Hasta mediados de diciembre de 2026, el firmware del collar de Internet of Dogs solo había corrido en el host, contra simuladores, y como build Xtensa con compilación cruzada en Docker. Después empezó a correr en un kit de desarrollo físico **LILYGO T-SIM7080G-S3**. Este artículo resume lo que verificaron esas primeras pruebas en banco, lo que detectaron y lo que todavía no corrió en silicio.

<!-- more -->

## El hardware y el firmware

El collar prototipo se basa en un kit de desarrollo comercial, la LILYGO T-SIM7080G-S3:

- un microcontrolador **ESP32-S3**;
- un módem **SIMCom SIM7080G** para LTE-M, NB-IoT y GNSS;
- un circuito integrado de gestión de energía **AXP2101**, que carga la batería y conmuta las líneas de alimentación.

El firmware es Rust `#![no_std]` sobre `esp-hal` y `esp-rtos` con el executor Embassy. No tiene heap ni `unsafe`, y los lints de la familia de los panics están denegados. Cada arranque ejecuta un ciclo de despertar y vuelve al sueño profundo, conservando un pequeño estado protegido con CRC en la memoria lenta del RTC. Dos watchdogs de hardware acotan la duración de cada despertar, y un manejador de panics alimenta un cortacircuitos de bucles de arranque.

El software de los hitos M0–M6 del firmware ya estaba integrado y verificado en el host. La pregunta para la puesta en marcha era simple: ¿se comporta igual en silicio?

## Cómo se hicieron las pruebas

Son pruebas en banco, hechas a mano sobre una sola placa, no en la CI. Cada una tiene un registro (en inglés) en el repositorio que conserva la captura serie literal, su procedencia y, no menos importante, lo que la prueba **no** verificó:

- [Primer arranque](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/hardware-bringup-boot-log.md) (2026-12-17)
- [Pruebas de funcionalidades en banco](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/hardware-bench-tests.md) (2026-12-17)
- [Diagnóstico del módem](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/hardware-modem-diagnostic.md) (2026-12-18)

## Día uno: arranque, energía, almacenamiento y recuperación

En el **primer arranque** pasaron todos los autotests en el dispositivo de M1–M6. El AXP2101 real (chip id `0x4a`) se inicializó y cargó una celda 18650 desde USB, las particiones de la flash SPI se montaron y `RtcState` sobrevivió a un `reboot` desde la consola.

Después, las **pruebas de funcionalidades en banco** ejercitaron los caminos de recuperación, que son los que más importan en un dispositivo que tiene que seguir funcionando sin supervisión en el collar de un perro:

- **Watchdog de hardware:** el MWDT de `TIMG0` reinició el chip tras un cuelgue provocado.
- **Cortacircuitos de bucles de arranque:** tres panics en menos de 120 s llevaron la placa al sueño de 900 s para bucles de arranque, en lugar de dejar que se colgara y se reiniciara una y otra vez.
- **Sueño profundo:** seis sueños profundos consecutivos de 5 s conservaron `RtcState`, con despertares por temporizador y por el botón `GPIO0` conciliados con el temporizador del RTC.
- **Margen de pila:** el uso máximo de la pila en un despertar completo en banco fue de 42 192 B.

## Día dos: el módem

El **diagnóstico del módem** puso en marcha la parte celular y GNSS del SIM7080G, junto con una lectura de registros del AXP2101.

| Comprobación | Resultado |
| --- | --- |
| Registro en LTE Cat-M1 (SIM de Movistar Argentina, banda 28) | 36,6 s en interiores, 1,7 s al aire libre |
| Activación del contexto PDP | 369 ms en interiores, 442 ms al aire libre |
| Primera posición GNSS al aire libre | TTFF de 28,0 s, 6 satélites a la vista, precisión horizontal (HPA) de hasta 15,9 m |

Dos salvedades mantienen honestos estos números. Provienen de una placa, una SIM y un lugar, así que son observaciones aisladas, no benchmarks. Y el tiempo hasta la primera posición (TTFF) de 28,0 s es una sola muestra, no una cifra de TTFF caracterizada.

## Dos suposiciones equivocadas, detectadas por el silicio

El resultado más valioso de las pruebas del módem no fue un número. Las pruebas detectaron dos suposiciones en el código que las pruebas en el host no podían detectar, porque esas pruebas codificaban las mismas suposiciones. Las dos ya están corregidas en el código:

1. **La línea BLDO1 está en 1800 mV, no en 3300 mV.** El firmware suponía 3300 mV para esta salida del AXP2101. La lectura de registros en la placa real mostró otra cosa.
2. **El SIM7080G envía una línea `+CGNSINF` de 18 campos, no de 21.** El parser de GNSS esperaba el formato más largo.

Para eso sirven los registros de puesta en marcha que anotan lo que cada prueba verificó y lo que no: un simulador solo sabe lo que le dijiste, y el hardware es el oráculo final.

## Lo que todavía no corrió en silicio

Mucho. Las pruebas en banco se detienen antes de la tarea real del collar, que es subir posiciones por la red celular. Todavía no se ejecutó en la placa física:

- el camino de producción `ModemSession`, ni ningún dato sobre el contexto PDP, así que **todavía no hay ninguna subida HTTP/TLS por la red celular**;
- una actualización OTA o un rollback;
- la medición del consumo (la autonomía de la batería sigue siendo una estimación basada en un modelo);
- cortes físicos de energía durante escrituras en la flash;
- las pruebas de resistencia de 1000 despertares y de 72 h.

En otras palabras, el collar físico obtiene una posición GNSS, pero todavía no subió ninguna al backend. Ese ciclo de despertar con subida por red celular aprovisionada, en silicio, es lo principal que queda pendiente.

## Sobre la caja

Quizá hayas visto nuestro render conceptual de una caja negra para esta placa. Es exactamente eso: un **render conceptual, no una fotografía**. La [caja del prototipo para el kit de desarrollo](https://github.com/lambdaclass/internet-of-dogs/blob/main/hardware/enclosure/prototype/README.md) es un borrador en OpenSCAD para la LILYGO T-SIM7080G-S3 y una celda 18650, de unos 117 x 39 x 46 mm según sus parámetros de CAD. No se imprimió ni se comprobó cómo encajan las piezas, y está pensada para el trabajo en banco y las primeras pruebas. El formato real del collar llegará con una PCB propia en una caja compacta IP67, el hito H2 de la [hoja de ruta](https://github.com/lambdaclass/internet-of-dogs/blob/main/ROADMAP.md).

Si tienes experiencia con GNSS de bajo consumo, IoT celular o dispositivos portátiles a batería, nos encantaría conocer tu opinión: [abre un issue](https://github.com/lambdaclass/internet-of-dogs/issues).
