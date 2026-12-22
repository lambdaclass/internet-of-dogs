+++
title = "Por qué construimos un rastreador GPS para mascotas de código abierto y con la privacidad primero"
description = "La mayoría de los rastreadores GPS para mascotas son sistemas cerrados que dejan de funcionar cuando el fabricante cambia de rumbo. Por qué Internet of Dogs es abierto desde el firmware del collar hasta el backend, y qué significa hoy “privacidad primero” en el código."
date = 2026-12-19
[taxonomies]
tags = ["proyecto", "privacidad", "hardware-abierto"]
+++

Un rastreador GPS en el collar de un perro responde una pregunta urgente: *¿dónde está mi perro en este momento?* La respuesta tiene que llegar cuando importa, y revela mucho más que la posición del perro. Internet of Dogs es una alternativa de código abierto a los rastreadores cerrados: hardware abierto, firmware abierto, un backend abierto y una aplicación abierta. Este artículo explica por qué, y qué significa eso hoy en el repositorio.

<!-- more -->

## El problema de los rastreadores cerrados

La mayoría de los rastreadores GPS para mascotas del mercado son sistemas cerrados. El hardware es propietario, el firmware es opaco, el servicio en la nube no se puede inspeccionar y hace falta pagar una suscripción mensual antes de que el dispositivo haga algo útil.

Ese diseño tiene dos consecuencias que los dueños rara vez ven de entrada:

- **El dispositivo depende del fabricante.** Si el fabricante cambia sus precios o apaga sus servidores, el rastreador deja de funcionar.
- **Tu historial de ubicaciones se maneja fuera de tu vista.** El historial de ubicaciones de una mascota es, en la práctica, un mapa de dónde vives y por dónde caminas cada día, y los servicios cerrados no te dejan ver cómo se almacena, se procesa o se comparte.

## Cuatro principios

Internet of Dogs se construye alrededor de cuatro principios. Cada uno es una restricción de diseño, no un eslogan, y cada uno ya da forma al código.

### Transparente

Los esquemáticos, los diseños de PCB, los archivos de la caja, el firmware, el backend y la aplicación están pensados para publicarse como código abierto, y la Licencia MIT cubre todo el proyecto, incluidos los archivos de diseño de hardware.

Hoy eso incluye el firmware del collar en Rust, el backend en Elixir, la aplicación web, la [especificación del protocolo](https://github.com/lambdaclass/internet-of-dogs/blob/main/protocol/README.md) entre el collar y el backend, un modelo TLA+ del protocolo de subida, la investigación de diseño y un [borrador CAD de la caja para el kit de desarrollo](https://github.com/lambdaclass/internet-of-dogs/blob/main/hardware/enclosure/prototype/README.md), todavía sin imprimir. Los esquemáticos, el diseño de la PCB y la lista de materiales llegarán con la placa propia en el hito H2.

### Privacidad primero

Los datos de ubicación pertenecen a su dueño, y el código del backend que los almacena y procesa está abierto a revisión. En concreto, el backend:

- permite iniciar sesión solo con Google o Apple, sin contraseñas;
- aísla los datos de cada dueño: todos los endpoints REST y WebSocket del panel requieren una sesión de dueño y solo devuelven los dispositivos de ese dueño;
- hace que el mapa comunitario de mascotas sea **opcional** (opt-in), con las mascotas nuevas configuradas en `Lost only`, de modo que otros dueños solo las ven mientras están reportadas explícitamente como perdidas.

El mapa comunitario recibió un escrutinio especial. Nuestra [investigación sobre la privacidad de la ubicación](https://github.com/lambdaclass/internet-of-dogs/blob/main/research/location-privacy.md) auditó la versión original y encontró problemas reales, entre ellos un oráculo basado en el `LIMIT` de SQL que filtraba información sobre la ubicación real y el acoplamiento entre el seguimiento en vivo (Live) y compartir la posición exacta. La primera fase de endurecimiento, P0, está implementada:

- un reporte explícito de mascota perdida, con vencimiento, independiente del modo de seguimiento;
- una proyección pública materializada, que es lo único que lee la API comunitaria;
- anclas estáticas de ~150 m, derivadas de una clave por dueño, para compartir una posición aproximada, que solo se actualizan cuando cambian;
- un alias comunitario opcional en lugar del nombre visible de la cuenta.

Un script de sondeo, `privacy_probe.py --verify`, comprueba P0 en la CI. Las zonas de privacidad alrededor de casa (P1) y las medidas anti-scraping (P2) todavía no están implementadas, y preferimos decirlo antes que dar a entender lo contrario.

### Sin ataduras

Los protocolos abiertos, los formatos de datos abiertos y un backend de código abierto mantienen tus datos portables. El collar se comunica con el backend mediante lotes JSON por HTTPS (`POST /api/v1/telemetry/batch`), y ese contrato de comunicación se especifica una sola vez, con vectores de prueba de referencia (golden vectors) que ambos lados deben pasar.

No hace falta ninguna suscripción del fabricante para usar el dispositivo ni el software. Una salvedad honesta: si el diseño final usa una radio celular, de todos modos necesitarás un plan de datos, del operador que elijas. La idea es que el proyecto aloje el backend por comodidad, con todo su código publicado; todavía no hay un despliegue alojado por el proyecto.

### Abierto para entender y extender

El proyecto está hecho para entenderse, repararse, modificarse y ampliarse. El firmware es Rust `#![no_std]`, sin heap y sin `unsafe`, y toda su lógica de dominio y de drivers vive en crates portables que se compilan y prueban en una computadora común. Solo un crate delgado de placa toca los periféricos del ESP32-S3.

No necesitas un collar para probar el sistema. Un simulador comunitario pone en marcha el backend y el mapa web reales con las mascotas de varios dueños; necesitas Docker con Compose v2 y Python 3:

```sh
cd backend
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py
```

Luego abre `http://localhost:8080/` y haz clic en un dueño de demostración. La [guía de la demo en vivo](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/live-demo.md) (en inglés) recorre lo que ve cada dueño.

## En qué punto está el proyecto

Internet of Dogs es un **prototipo activo**. En la tabla de funcionalidades del README, “prototipo” significa implementado en el repositorio y ejercitado por pruebas y simuladores, pero todavía no validado en campo.

- El seguimiento en tiempo real, las zonas seguras (círculos y polígonos), el historial de ubicaciones, las alertas de batería y el mapa comunitario están implementados y se ejercitan con collares **simulados**.
- El firmware de los hitos M0–M6 está terminado en software, y empezó la puesta en marcha en un kit de desarrollo físico LILYGO T-SIM7080G-S3, que ya incluye un registro en LTE Cat-M1 y una primera posición GNSS al aire libre. El collar físico **todavía no** subió ninguna posición al backend.
- La autonomía de la batería sigue siendo una estimación basada en un modelo: todavía no se midió ninguna corriente en hardware.
- La PCB propia, la caja de producción IP67 y las pruebas de campo todavía están por delante.

[ROADMAP.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/ROADMAP.md) describe lo que viene, y [CHANGELOG.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/CHANGELOG.md), lo que ya se integró.

## Cómo ayudar

El proyecto está en una etapa temprana, y por eso este es el mejor momento para darle forma. Nos interesan especialmente los comentarios sobre la arquitectura y las preguntas de diseño abiertas (conectividad, presupuesto de energía, plataforma de la aplicación, caja), la experiencia con GNSS de bajo consumo, radios celulares o LoRa y dispositivos portátiles a batería, los casos de uso de dueños de mascotas y los antecedentes (prior art) de los que valga la pena aprender.

[Abre un issue](https://github.com/lambdaclass/internet-of-dogs/issues) para iniciar una conversación.
