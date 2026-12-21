+++
title = "Collar y backend en sintonía: golden vectors, simulación de fallas y TLA+"
description = "El firmware del collar está escrito en Rust, el backend en Elixir, y ambos comparten un único contrato de comunicación. Tres capas los mantienen de acuerdo: golden vectors compartidos, un simulador de fallas de extremo a extremo con semilla y una especificación TLA+ del protocolo de subida, verificada con un model checker."
date = 2026-12-21
[taxonomies]
tags = ["verificación", "protocolo", "métodos-formales", "firmware", "backend"]
+++

Un rastreador GPS es un sistema distribuido con un nodo muy poco confiable. El collar duerme entre despertares, pierde cobertura, funciona a batería y puede quedarse sin energía en cualquier momento. El backend tiene que darle sentido a lo que llegue. En Internet of Dogs, esas dos mitades están escritas en lenguajes distintos: el firmware del collar es Rust `#![no_std]` y el backend es Elixir sobre la BEAM. Este artículo cuenta cómo hacemos que se mantengan de acuerdo.

<!-- more -->

## Un contrato, dos implementaciones

El collar reporta al backend con **lotes JSON por HTTPS** (`POST /api/v1/telemetry/batch`), y la configuración vigente del backend viaja de vuelta en cada respuesta. El esquema de petición y respuesta hace que el cambio remoto de modo sea simple, sin un broker de mensajes. De todos modos, una sesión MQTT persistente no sobreviviría al sueño profundo del collar.

Alrededor de ese intercambio hay muchos detalles compartidos: la forma de las peticiones de telemetría, las respuestas de subida con la configuración incluida, los límites de configuración, los niveles de batería y los códigos de estado. Si el firmware y el backend llegaran a discrepar en cualquiera de ellos, un collar en uso podría enviar datos que el backend rechaza, o interpretar mal una configuración que debería haber aplicado.

Cuando el collar no puede alcanzar el backend, guarda las posiciones en una cola a prueba de cortes de energía en su flash SPI NOR, que descarta la posición más antigua cuando se llena, y las sube más tarde. Del otro lado, el backend ejecuta la ingesta de telemetría, la deduplicación, la evaluación de geocercas y la creación de alertas en una sola transacción de base de datos.

Tres capas de verificación cubren este contrato, y cada una responde una pregunta distinta:

| Capa | Pregunta que responde | Cuándo corre |
| --- | --- | --- |
| **V2:** golden vectors compartidos | ¿Ambos lados coinciden en los bytes? | En ambas suites de pruebas, en la CI |
| **V4:** simulador de fallas determinista | ¿El sistema completo se comporta bien ante fallas, de extremo a extremo? | En cada pull request y cada noche |
| **V5:** modelo TLA+ | ¿Es correcto el protocolo de subida en sí, en todos los comportamientos dentro de los límites del modelo? | En la CI |

## V2: una especificación, golden vectors en ambos lados

El contrato de comunicación se especifica **una sola vez**, en [protocol/README.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/protocol/README.md). Junto a él, `protocol/vectors/` contiene los vectores de prueba de referencia (golden vectors): ejemplos concretos de peticiones y respuestas con su interpretación esperada.

Ambas implementaciones leen los mismos archivos de vectores. El `cargo test` del firmware los comprueba en Rust, y el `mix test` del backend los comprueba en Elixir:

```sh
# Pruebas del firmware en el host, incluidos los vectores del protocolo
cd firmware && cargo test --workspace

# Pruebas del backend (mix test) en la etapa test del Dockerfile, desde la raíz del repositorio
docker build -f backend/Dockerfile --target test .
```

El efecto es que **ningún lado puede cambiar el contrato por su cuenta**. Cambiar un límite o un código de estado en un lado hace fallar las pruebas de ese lado hasta que también cambien la especificación y los vectores, y entonces fallan las pruebas del otro lado hasta que se ponga al día.

Vale la pena mencionar una limitación: los tipos de Rust y de Elixir todavía se escriben a mano. Los vectores detectan cualquier divergencia entre ellos, pero no generan ninguna de las dos implementaciones.

## V4: un simulador de fallas determinista y con semilla

Los golden vectors comprueban mensajes sueltos. No dicen nada sobre lo que pasa a lo largo de muchos despertares, con una base de datos real, cuando las cosas salen mal. Ese es el trabajo del simulador de fallas de V4, `host-sim vopr`.

Ejecuta la **lógica del firmware en el host** contra el **backend real**, que corre en su stack de Docker Compose, e inyecta fallas en el camino. Esto es posible gracias a cómo está estructurado el firmware: toda la lógica de dominio y de drivers vive en crates portables que se compilan y prueban en una computadora común, y solo un crate delgado de placa toca el ESP32-S3. El simulador ejercita el mismo código que corre en el collar, no una reimplementación.

La simulación es **determinista y con semilla**, así que cada ejecución es reproducible: la misma semilla repite la misma ejecución, lo que convierte una falla poco frecuente en un bug que se puede investigar. Corre en cada pull request y cada noche en GitHub Actions. El razonamiento detrás del diseño, incluido por qué usa el firmware y el backend reales y cómo se mantiene reproducible, está en [research/deterministic-fault-simulation.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/research/deterministic-fault-simulation.md) (en inglés).

## V5: un modelo TLA+ del protocolo de subida

Las pruebas y las simulaciones toman muestras de los comportamientos posibles. Un model checker los explora de forma exhaustiva, dentro de ciertos límites. El hito V5 agrega un [modelo TLA+ del protocolo de subida](https://github.com/lambdaclass/internet-of-dogs/blob/main/formal/README.md) que **TLC**, el model checker de TLA+, verifica dentro de límites declarados.

Dos detalles hacen que esto sea más que un trámite:

- **Los límites son explícitos.** Un resultado de model checking vale para la configuración que se verificó, no para cualquier tamaño posible. Declarar los límites deja claro exactamente qué se verificó.
- **Las variantes rotas a propósito deben fallar.** Junto al modelo real hay variantes con fallas conocidas, y la verificación solo pasa si TLC rechaza cada una de ellas. Una propiedad que nunca falla podría ser vacua; una propiedad que atrapa un bug plantado está haciendo un trabajo real.

## Lo que esto no cubre

Estas capas hacen que el contrato entre el collar y el backend sea difícil de romper por accidente, pero no son toda la historia:

- Ninguna corre en el collar físico. La puesta en marcha del hardware es un frente aparte y manual, y la subida por red celular aprovisionada sobre HTTP/TLS todavía no corrió en silicio (ver el [artículo sobre la puesta en marcha](@/blog/first-bench-bring-up-lte-gnss.es.md)).
- El protocolo en sí todavía tiene preguntas abiertas: una codificación más compacta para enlaces limitados y el versionado del protocolo.
- [ROADMAP.md](https://github.com/lambdaclass/internet-of-dogs/blob/main/ROADMAP.md) mantiene una lista de las brechas de verificación conocidas, junto al modelo de confianza.

Si tienes experiencia con model checking, simulación determinista o diseño de protocolos para dispositivos con recursos limitados, nos gustaría saber de ti. [Abre un issue](https://github.com/lambdaclass/internet-of-dogs/issues) para iniciar una conversación.
