+++
title = "Internet of Dogs"
description = "Hardware y aplicación de código abierto para rastrear mascotas por GPS en tiempo real: firmware del collar en Rust, un backend en Elixir sobre TimescaleDB + PostGIS y una aplicación web con OpenStreetMap, sin suscripción obligatoria y sin ataduras."
template = "index.html"

[extra]
status_badge = "Prototipo activo · puesta en marcha del hardware en curso"
headline = "Un rastreador GPS abierto para perros, del collar a la nube"
lede = "Internet of Dogs es hardware y software de código abierto para rastrear mascotas por GPS en tiempo real: firmware del collar en Rust, un backend en Elixir sobre TimescaleDB + PostGIS y una aplicación web con OpenStreetMap. Sin nube cerrada, sin suscripción obligatoria y con los datos de ubicación en manos de su dueño."
hero_caption = "Render conceptual, no una fotografía: la caja del prototipo para el kit de desarrollo LILYGO T-SIM7080G-S3 y una celda 18650. Todavía no se imprimió, difiere del CAD en algunos puntos y en el hito H2 la reemplazará una PCB propia en una caja compacta IP67."
tech = ["Rust #![no_std] + Embassy", "ESP32-S3 · SIM7080G · AXP2101", "Elixir / Phoenix", "TimescaleDB + PostGIS", "PWA con OpenStreetMap", "TLA+ · golden vectors", "Licencia MIT"]
hero_image_alt = "Render conceptual de una caja negra, rectangular y de bordes redondeados, rotulada “LILYGO T-SIM7080G-S3, 18650 battery, PETG case”, con un puerto USB-C, una ventana cuadrada gris claro y ranuras para la correa."

[extra.features]
eyebrow = "Por qué Internet of Dogs"
title = "Un rastreador que puedes inspeccionar, tener y reparar"
lede = "La mayoría de los rastreadores GPS para mascotas son sistemas cerrados: hardware propietario, firmware opaco, una nube que no puedes inspeccionar y una suscripción sin la cual el dispositivo no hace nada útil. Si el fabricante cambia sus precios o apaga sus servidores, el rastreador deja de funcionar, y el historial de ubicaciones de tu mascota es, en la práctica, un mapa de dónde vives y por dónde caminas cada día."

[extra.architecture]
eyebrow = "Arquitectura del sistema"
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
icon = "eye"
title = "Transparente"
text = "El firmware, el backend, la aplicación web, el protocolo de comunicación, el modelo formal y el CAD de la caja se publican como código abierto bajo la Licencia MIT, que también cubre los archivos de diseño de hardware."
detail = "Los esquemáticos, el diseño de la PCB y la lista de materiales llegarán con la placa propia en el hito H2."

[[extra.pillars]]
icon = "shield"
title = "Privacidad primero"
text = "Los datos de ubicación pertenecen a su dueño. Cada endpoint del panel requiere una sesión de dueño y devuelve solo los dispositivos de ese dueño, y el inicio de sesión es solo con Google o Apple, sin contraseñas."
detail = "Compartir en el mapa comunitario de mascotas es opcional (opt-in), por defecto queda en “Lost only” (solo si está perdida), ofrece una posición aproximada de ~150 m y se sirve únicamente desde una proyección pública separada."

[[extra.pillars]]
icon = "unlock"
title = "Sin ataduras"
text = "Un protocolo abierto, formatos de datos abiertos y un backend de código abierto mantienen tus datos portables. No hace falta ninguna suscripción del fabricante para usar el dispositivo ni el software."
detail = "Con una radio celular sí necesitas un plan de datos, del operador que elijas."

[[extra.pillars]]
icon = "wrench"
title = "Hackeable"
text = "Pensado para entenderse, repararse, modificarse y ampliarse. La lógica del firmware vive en crates portables de Rust que se compilan y prueban en una computadora común; solo un crate delgado de placa toca el ESP32-S3."
detail = "Un simulador comunitario pone en marcha el backend y el mapa reales, así que puedes probarlo con Docker y sin collar."

[[extra.components]]
icon = "collar"
title = "Hardware del collar"
role = "Un dispositivo pequeño y resistente a la intemperie en el collar: receptor GNSS, microcontrolador, radio inalámbrica, batería y carga."
today = "Kit de desarrollo LILYGO T-SIM7080G-S3 (ESP32-S3, SIM7080G LTE-M/NB-IoT + GNSS, PMU AXP2101). La puesta en marcha en una placa física está en curso; hay una PCB propia prevista para H2."
link = "hardware/enclosure/prototype/README.md"
link_label = "Borrador de la caja"

[[extra.components]]
icon = "chip"
title = "Firmware en Rust"
role = "Obtiene posiciones GNSS, gestiona los estados de energía, guarda datos mientras no hay conexión y reporta la ubicación y la telemetría del dispositivo."
today = "Rust #![no_std] sobre esp-hal + esp-rtos con el executor Embassy: sin heap y sin unsafe. Sueño profundo, una cola en flash SPI a prueba de cortes de energía, dos watchdogs de hardware y OTA de doble partición con rollback automático (todavía no probada en silicio)."
link = "firmware/README.md"
link_label = "firmware/"

[[extra.components]]
icon = "server"
title = "Backend"
role = "Recibe y almacena la telemetría, evalúa geocercas, genera alertas y sirve la API."
today = "Elixir sobre la BEAM (Phoenix, Bandit, Ecto) con TimescaleDB + PostGIS: ingesta, deduplicación, evaluación de geocercas y creación de alertas en una sola transacción. Las alertas se entregan por Web Push y webhooks firmados."
link = "backend/README.md"
link_label = "backend/"

[[extra.components]]
icon = "map"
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
eyebrow = "Estado actual y puesta en marcha"
title = "Un prototipo activo, verificado paso a paso"
lede = "Aquí, “prototipo” significa implementado en el repositorio y ejercitado por pruebas y simuladores, pero todavía no validado en campo. La puesta en marcha del hardware se hace a mano sobre una única LILYGO T-SIM7080G-S3 física, no en la CI."
# La plantilla arma: note_roadmap ROADMAP.md(enlace) note_changelog CHANGELOG.md(enlace).
note_roadmap = "Los hitos y los criterios de aceptación están en"
note_changelog = "; lo que ya se integró, en"
works = [
  "Los hitos M0–M6 del firmware, en software: la máquina de estados del ciclo de despertar, los drivers del SIM7080G y del AXP2101, el sueño profundo y la OTA de doble partición con relectura SHA-256 y rollback, verificados en el host, en simuladores y con un build Xtensa en Docker.",
  "Puesta en marcha en banco sobre una placa física, a mano: autotests en el dispositivo, carga y lectura de registros del AXP2101, montaje de la flash SPI, un reinicio por watchdog de hardware, el cortacircuitos de bucles de arranque y el estado conservado durante el sueño profundo.",
  "Un registro (attach) en vivo en LTE Cat-M1 con activación del contexto PDP, y una primera posición GNSS al aire libre (TTFF de 28,0 s, 6 satélites a la vista).",
  "El backend y la aplicación web: inicio de sesión con Google y Apple, aislamiento de datos por dueño, zonas seguras circulares y poligonales, Web Push y webhooks firmados con HMAC.",
  "Un mapa comunitario de mascotas opcional (opt-in) con el endurecimiento de privacidad de ubicación P0, además de un simulador comunitario que puedes ejecutar con Docker y sin collar.",
  "Los golden vectors, el simulador de fallas y el modelo TLA+, todos en la CI de GitHub Actions.",
]
pending = [
  "El ciclo de despertar con subida por red celular aprovisionada (HTTP/TLS) en silicio: el collar físico ya obtiene una posición GNSS, pero todavía no subió ninguna.",
  "Una actualización OTA y un rollback en silicio.",
  "La medición del consumo en sueño profundo, y las pruebas de resistencia en hardware de 1000 despertares y de 72 h.",
  "El resto del hito B2 del backend: limitación de tasa, una lista de orígenes permitidos para CORS y una fecha de corte para los collares antiguos sin token.",
  "Las fases de privacidad de ubicación P1 (zonas de privacidad alrededor de casa) y P2 (anti-scraping).",
  "Una PCB propia y una caja de producción IP67 (H2).",
  "Pruebas de campo (H3).",
]
+++

### Pruébalo sin collar

Un simulador pone en marcha el backend y el mapa web reales con las mascotas de varios dueños. Necesitas Docker con Compose v2 y Python 3 (solo la biblioteca estándar, nada que instalar). Desde la raíz del repositorio:

```sh
cd backend
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py
```

Luego abre `http://localhost:8080/` y haz clic en un dueño de demostración para iniciar sesión con un solo clic (un inicio de sesión de demostración que solo existe con `DEMO_MODE=true`). Detén el stack con `docker compose down -v`, que además borra la base de datos de demostración. La [guía de la demo en vivo](https://github.com/lambdaclass/internet-of-dogs/blob/main/docs/live-demo.md) (en inglés) tiene el recorrido completo.
