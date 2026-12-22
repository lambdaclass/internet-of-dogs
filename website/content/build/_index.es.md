+++
title = "Build in the open"
description = "Cómo está hecho Internet of Dogs y cómo construir y ejecutar el tuyo: firmware del collar en Rust, un backend en Elixir sobre TimescaleDB + PostGIS, una aplicación web con OpenStreetMap y qué funciona hoy."
template = "build.html"

[extra]
status_line = "Puesta en marcha del prototipo · LILYGO T-SIM7080G-S3"
headline = "Cómo está hecho y cómo construir el tuyo"
lede = "Internet of Dogs es hardware y software de código abierto para rastrear mascotas por GPS en tiempo real: firmware del collar en Rust, un backend en Elixir sobre TimescaleDB + PostGIS y una aplicación web con OpenStreetMap. Esta página explica el diseño, cómo se verifica, qué funciona hoy y cómo ejecutarlo por tu cuenta."
hero_caption = "Render conceptual, no una fotografía: la caja del prototipo para el kit de desarrollo LILYGO T-SIM7080G-S3 y una celda 18650. Todavía no se imprimió, difiere del CAD en algunos puntos y en el hito H2 la reemplazará una PCB propia en una caja compacta IP67."
tech = ["Rust #![no_std] + Embassy", "ESP32-S3 · SIM7080G · AXP2101", "Elixir / Phoenix", "TimescaleDB + PostGIS", "PWA con OpenStreetMap", "TLA+ · golden vectors", "Licencia MIT"]
hero_image_alt = "Render conceptual de una caja negra, rectangular y de bordes redondeados, rotulada “LILYGO T-SIM7080G-S3, 18650 battery, PETG case”, con un puerto USB-C, una ventana cuadrada gris claro y ranuras para la correa."

[extra.features]
title = "Un rastreador que puedes inspeccionar, tener y reparar"
lede = "La mayoría de los rastreadores GPS para mascotas son sistemas cerrados: hardware propietario, firmware opaco, una nube que no puedes inspeccionar y una suscripción sin la cual el dispositivo no hace nada útil. Si el fabricante cambia sus precios o apaga sus servidores, el rastreador deja de funcionar, y el historial de ubicaciones de tu mascota es, en la práctica, un mapa de dónde vives y por dónde caminas cada día."

[extra.architecture]
title = "Cuatro partes, un contrato abierto"
lede = "El collar se despierta, obtiene una posición GNSS y sube lotes JSON por HTTPS. El backend los almacena, evalúa las zonas seguras y los niveles de batería, genera alertas y devuelve la configuración vigente del collar en cada respuesta. La aplicación complementaria lo muestra todo en un mapa."
verification_title = "Verificación y métodos formales"
verification_lede = "El firmware y el backend son bases de código separadas, en lenguajes distintos. Tres capas, todas en la CI de GitHub Actions, se aseguran de que sigan de acuerdo entre sí."

# El diagrama de flujo de datos. La plantilla agrega un enlace a protocol/ después de `caption`.
[extra.architecture.flow]
collar = "Collar"
collar_parts = "GNSS · MCU + firmware · radio LTE-M / NB-IoT · batería + PMU"
collar_to_backend = "posición + telemetría del dispositivo"
backend_to_collar = "cambios de configuración"
backend = "Backend"
backend_parts = "Phoenix · TimescaleDB · PostGIS"
backend_to_app = "ubicación en vivo, historial, alertas"
app_to_backend = "zonas seguras, ajustes del dispositivo"
app = "App complementaria"
app_parts = "PWA con OpenStreetMap"
caption = "Responsabilidades y flujo de datos entre el collar, el backend y la aplicación complementaria. El contrato de comunicación entre el collar y el backend está especificado en"

[extra.cta]
title = "Ayuda a darle forma desde el principio"
text = "Son bienvenidos los comentarios sobre la arquitectura y las preguntas de diseño abiertas, la experiencia con GNSS de bajo consumo, radios celulares o LoRa y dispositivos portátiles a batería, los casos de uso de dueños de mascotas y los antecedentes (prior art) de los que valga la pena aprender."

[[extra.pillars]]
title = "Transparente"
text = "El firmware, el backend, la aplicación web, el protocolo de comunicación, el modelo formal y el CAD de la caja se publican como código abierto bajo la Licencia MIT, que también cubre los archivos de diseño de hardware."
detail = "Los esquemáticos, el diseño de la PCB y la lista de materiales llegarán con la placa propia en el hito H2."

[[extra.pillars]]
title = "Privacidad primero"
text = "Los datos de ubicación pertenecen a su dueño. Cada endpoint del panel requiere una sesión de dueño y devuelve solo los dispositivos de ese dueño, y el inicio de sesión es solo con Google o Apple, sin contraseñas."
detail = "Compartir en el mapa comunitario de mascotas es opcional (opt-in), por defecto queda en “Lost only” (solo si está perdida), ofrece una posición aproximada de ~150 m y se sirve únicamente desde una proyección pública separada."

[[extra.pillars]]
title = "Sin ataduras"
text = "Un protocolo abierto, formatos de datos abiertos y un backend de código abierto mantienen tus datos portables. No hace falta ninguna suscripción del fabricante para usar el dispositivo ni el software."
detail = "Con una radio celular sí necesitas un plan de datos, del operador que elijas."

[[extra.pillars]]
title = "Abierto para entender y extender"
text = "Pensado para entenderse, repararse, modificarse y ampliarse. La lógica del firmware vive en crates portables de Rust que se compilan y prueban en una computadora común; solo un crate delgado de placa toca el ESP32-S3."
detail = "Un simulador comunitario pone en marcha el backend y el mapa reales, así que puedes probarlo con Docker y sin collar."

[[extra.components]]
title = "Hardware del collar"
role = "Un dispositivo pequeño y resistente a la intemperie en el collar: receptor GNSS, microcontrolador, radio inalámbrica, batería y carga."
today = "Kit de desarrollo LILYGO T-SIM7080G-S3 (ESP32-S3, SIM7080G LTE-M/NB-IoT + GNSS, PMU AXP2101). La puesta en marcha en una placa física está en curso; hay una PCB propia prevista para H2."
link = "hardware/enclosure/prototype/README.md"
link_label = "Borrador de la caja"

[[extra.components]]
title = "Firmware en Rust"
role = "Obtiene posiciones GNSS, gestiona los estados de energía, guarda datos mientras no hay conexión y reporta la ubicación y la telemetría del dispositivo."
today = "Rust #![no_std] sobre esp-hal + esp-rtos con el executor Embassy: sin heap y sin unsafe. Sueño profundo, una cola en flash SPI a prueba de cortes de energía, dos watchdogs de hardware y OTA de doble partición con rollback automático (todavía no probada en silicio)."
link = "firmware/README.md"
link_label = "firmware/"

[[extra.components]]
title = "Backend"
role = "Recibe y almacena la telemetría, evalúa geocercas, genera alertas y sirve la API."
today = "Elixir sobre la BEAM (Phoenix, Bandit, Ecto) con TimescaleDB + PostGIS: ingesta, deduplicación, evaluación de geocercas y creación de alertas en una sola transacción. Las alertas se entregan por Web Push y webhooks firmados."
link = "backend/README.md"
link_label = "backend/"

[[extra.components]]
title = "PWA complementaria"
role = "Muestra la ubicación en vivo y el historial en un mapa, gestiona las zonas seguras y entrega notificaciones."
today = "Una aplicación web sobre OpenStreetMap, servida por el backend: ubicación en vivo, historial, edición de zonas seguras circulares y poligonales, alertas y un mapa comunitario de mascotas de solo lectura. Todavía sin service worker."
link = "backend/README.md#live-map"
link_label = "Docs del mapa en vivo"

[[extra.verification]]
code = "V2"
title = "Golden vectors compartidos del protocolo"
text = "El contrato de comunicación entre el collar y el backend se especifica una sola vez. Sus vectores de prueba de referencia (golden vectors) los leen tanto el cargo test del firmware como el mix test del backend, así que ningún lado puede cambiar el contrato por su cuenta."
link = "protocol/README.md"

[[extra.verification]]
code = "V4"
title = "Simulador de fallas determinista"
text = "Una simulación de extremo a extremo, con semilla y reproducible, ejecuta la lógica del firmware en el host contra el backend real en Compose, en cada pull request y cada noche (host-sim vopr)."
link = "firmware/README.md#deterministic-fault-simulation-host-sim-vopr"

[[extra.verification]]
code = "V5"
title = "Modelo TLA+ del protocolo de subida"
text = "TLC verifica el modelo del protocolo de subida dentro de límites declarados, y unas variantes rotas a propósito deben fallar, lo que demuestra que las comprobaciones no son vacuas."
link = "formal/README.md"

[extra.status]
title = "Un prototipo activo, verificado paso a paso"
lede = "Aquí, “prototipo” significa implementado en el repositorio y ejercitado por pruebas y simuladores, pero todavía no validado en campo. La puesta en marcha del hardware se hace a mano sobre una única LILYGO T-SIM7080G-S3 física, no en la CI."
# La plantilla arma: note_roadmap ROADMAP.md(enlace) note_changelog CHANGELOG.md(enlace).
note_roadmap = "Los hitos y los criterios de aceptación están en"
note_changelog = "; lo que ya se integró, en"
works = [
  "Los hitos M0–M6 del firmware, en software: la máquina de estados del ciclo de despertar, los drivers del SIM7080G y del AXP2101, el sueño profundo y la OTA de doble partición con relectura SHA-256 y rollback, verificados en el host, en simuladores y con un build Xtensa en Docker.",
  "Puesta en marcha en banco sobre una placa física, a mano: autotests en el dispositivo, carga y lectura de registros del AXP2101, montaje de la flash SPI, un reinicio por watchdog de hardware, el cortacircuitos de bucles de arranque y el estado conservado durante el sueño profundo.",
  "Un registro (attach) en vivo en LTE Cat-M1 con activación del contexto PDP, y una primera posición GNSS al aire libre (TTFF de 28,0 s, 6 satélites a la vista).",
  "Una primera caminata a batería y sin cables: 9 posiciones GNSS obtenidas y las 9 subidas por LTE Cat-M1 y HTTPS (TLS 1.2) con el firmware aprovisionado.",
  "El backend y la aplicación web: inicio de sesión con Google y Apple, aislamiento de datos por dueño, zonas seguras circulares y poligonales, Web Push y webhooks firmados con HMAC.",
  "Un mapa comunitario de mascotas opcional (opt-in) con el endurecimiento de privacidad de ubicación P0, además de un simulador comunitario que puedes ejecutar con Docker y sin collar.",
  "Los golden vectors, el simulador de fallas y el modelo TLA+, todos en la CI de GitHub Actions.",
]
pending = [
  "Una segunda caminata para medir tres correcciones hechas después de la primera: un tiempo de espera GNSS en caliente más largo, una cadencia más rápida en modo Live y la intensidad de señal en cada subida.",
  "Una actualización OTA y un rollback en silicio.",
  "La medición del consumo en sueño profundo, y las pruebas de resistencia en hardware de 1000 despertares y de 72 h.",
  "El resto del hito B2 del backend: limitación de tasa, una lista de orígenes permitidos para CORS y una fecha de corte para los collares antiguos sin token.",
  "Las fases de privacidad de ubicación P1 (zonas de privacidad alrededor de casa) y P2 (anti-scraping).",
  "Una PCB propia y una caja de producción IP67 (H2).",
  "Pruebas de campo (H3).",
]

# Sección 04. Los pasos son el cuerpo en Markdown, más abajo.
[extra.build]
title = "Cómo construir el tuyo"
lede = "No necesitas un collar para empezar: un simulador pone en marcha el backend y el mapa reales. Cada paso empieza en la raíz del repositorio."
+++

### 1. Ejecutar el backend con una comunidad simulada

Necesitas Docker con Compose v2 y Python 3 (solo la biblioteca estándar, nada que instalar).

```sh
cd backend
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py
```

Luego abre `http://localhost:8080/` y haz clic en un dueño de demostración para iniciar sesión con un solo clic (un inicio de sesión de demostración que solo existe con `DEMO_MODE=true`). Detén el stack con `docker compose down -v`, que además borra la base de datos de demostración. La [guía de la demo en vivo](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/live-demo.md) (en inglés) tiene el recorrido completo.

### 2. Probar y compilar el firmware

La lógica del firmware se compila y se prueba en una computadora común con Rust estable 1.95 o posterior. El primer comando ejecuta todas las comprobaciones en el host; el segundo, solo el simulador de fallas contra un backend en el mismo proceso; y el tercero compila la imagen para el ESP32-S3 (Xtensa) dentro de Docker, así que no hay que instalar ningún toolchain embebido.

```sh
./firmware/scripts/check-host.sh
cargo run --manifest-path firmware/Cargo.toml -p host-sim -- vopr --mock
./firmware/scripts/build-esp32s3.sh
```

El resultado queda en `firmware/target/esp32s3/`. Para cargarlo en una LILYGO T-SIM7080G-S3 y aprovisionarla, sigue las secciones de flasheo y aprovisionamiento del [README del firmware](https://github.com/lambdaclass/internet-of-dogs/blob/main/firmware/README.md) (en inglés).

### 3. Revisar la caja del kit de desarrollo

La caja para el kit de desarrollo y una celda 18650 es un borrador paramétrico en OpenSCAD, en [`hardware/enclosure/prototype/`](https://github.com/lambdaclass/internet-of-dogs/blob/main/hardware/enclosure/prototype/README.md) (en inglés). Todavía no se imprimió ni se comprobó el encaje, así que conviene leer su lista de problemas conocidos del CAD antes de una primera impresión. Está pensada para el banco de pruebas: el kit de desarrollo es demasiado pesado para un perro pequeño o mediano.
