+++
title = "Internet of Dogs"
description = "Un rastreador GPS abierto para perros, con una comunidad de mascotas detrás: ubicación en vivo, zonas seguras y alertas de mascotas perdidas, privado por defecto y sin suscripción obligatoria. Con lista de espera."
template = "index.html"

# El texto de esta página evita las formas verbales propias de "tú" o de "vos",
# salvo el botón de la lista de espera ("Anotate"), que está en config.toml.
[extra]
status_line = "Prototipo · todavía no está a la venta"
headline = "Un rastreador GPS abierto, con una comunidad de mascotas detrás"
lede = "Para saber dónde está tu perro, y contar con los vecinos si alguna vez se pierde. Estamos construyendo una comunidad de mascotas, y todo es abierto."

# La ilustración de la portada: un barrio inventado, dibujado en templates/components.html.
[extra.map]
alt = "Ilustración de un mapa de barrio. Dos perros, Luna y Toby, aparecen dentro de círculos punteados que marcan una zona aproximada. Un tercer perro, Coco, está reportado como perdido y aparece con un pin destacado en un punto exacto."
caption = "Ilustración del mapa comunitario. Los círculos punteados son zonas aproximadas de unos 150 m; el pin destacado es un perro reportado como perdido, en su ubicación exacta."
lost = "perdido"

[extra.why]
title = "Una comunidad para mascotas, y todo abierto"
lede = "La mayoría de los rastreadores GPS terminan en tu teléfono. Este además conecta a los dueños de la zona, sin hacer públicos los paseos de tu perro."

[[extra.reasons]]
title = "Vecinos que pueden ayudar"
text = "Al sumarse al mapa de mascotas del barrio, tu perro aparece en un punto aproximado, dentro de unos 150 m. Sin sumarse, queda oculto salvo con un reporte de mascota perdida. Ese reporte comparte la ubicación exacta, para que otros dueños puedan ayudar a que vuelva a casa."

[[extra.reasons]]
title = "Abierto y tuyo para siempre"
text = "El software del collar, el servidor y la aplicación ya son abiertos, y publicamos los diseños de hardware a medida que los hacemos: sin caja negra y sin suscripción obligatoria del fabricante. Si una empresa cambia sus precios o apaga sus servidores, tu rastreador no se convierte en basura electrónica, porque cualquiera puede poner en marcha el servicio."

[[extra.reasons]]
title = "Privado por defecto"
text = "Tu casa y tus paseos de todos los días siguen siendo tuyos. Los demás dueños no pueden ver dónde está tu perro, salvo por decisión tuya, y el mapa comunitario nunca muestra el historial de paseos."

[extra.overview]
title = "Qué hacen el collar y la aplicación"
lede = "Un dispositivo pequeño en el collar, y una aplicación con un mapa."

[[extra.features]]
title = "Ubicación en vivo e historial de paseos"
text = "Tu perro en el mapa, y los paseos y recorridos anteriores para volver a mirarlos."

[[extra.features]]
title = "Zonas seguras y alertas"
text = "Lugares marcados como tu casa o el patio, con una alerta cuando tu perro sale o vuelve, o cuando al collar le queda poca batería."

[[extra.features]]
title = "Modo perdido y mapa comunitario"
text = "Con un reporte de mascota perdida, otros dueños ven una alerta y la ubicación exacta, hasta que tu perro aparece o el reporte vence."

[[extra.features]]
title = "Cuida la batería"
text = "El collar duerme entre una actualización y otra, y se reporta menos seguido mientras tu perro descansa. Todavía no medimos la autonomía en hardware real, así que no damos una cifra."

[extra.prototype]
title = "En qué punto estamos"
paragraphs = [
  "Esto es un prototipo, no un producto que ya se pueda comprar. La aplicación funciona con collares simulados, y un collar armado con un kit de desarrollo ya hizo su primera caminata a batería, enviando su ubicación por la red celular.",
  "El kit de desarrollo es demasiado voluminoso para el uso diario. Una unidad compacta y resistente a la intemperie está prevista para un hito de hardware posterior (H2), seguida de pruebas de campo.",
  "Por ahora la aplicación funciona en el navegador y muestra alertas solo mientras está abierta. El collar también necesita un plan de datos móviles, de cualquier operador.",
]
image_alt = "Render conceptual de una caja negra, rectangular y de bordes redondeados, rotulada “LILYGO T-SIM7080G-S3, 18650 battery, PETG case”, con un puerto USB-C, una ventana cuadrada gris claro y ranuras para la correa."
image_caption = "Render conceptual, no una fotografía: la caja de nuestro kit de desarrollo. Todavía no se imprimió, y no es el collar final."

# El formulario de la lista de espera. Su destino es `waitlist_url`, en config.toml;
# mientras esté vacío, al enviarlo se muestra `not_connected` y un enlace al repositorio.
[extra.waitlist]
title = "¿Uno para tu perro?"
lede = "Todavía no hay nada para comprar. La lista de espera es para avisar cuando haya un collar para probar."
email_label = "Correo electrónico"
email_placeholder = "nombre@ejemplo.com"
not_connected = "El formulario de la lista de espera todavía no está conectado. No guarda ni envía tu correo, así que no quedaste en ninguna lista. Para saber cuándo abre, la opción es"
not_connected_link = "seguir el repositorio en GitHub"

[extra.open]
title = "Todo se construye a la vista"
text = "Construimos todo esto en público, incluidas las partes que todavía no funcionan. Cualquiera puede ver cómo está hecho, revisar cómo se tratan los datos de ubicación o construir el suyo."

# Filas del índice de esta sección. `anchor` es el id de una sección de la página /es/build/.
[[extra.open.links]]
title = "Cómo funciona"
text = "Las cuatro partes del sistema, y cómo las verificamos"
anchor = "architecture"

[[extra.open.links]]
title = "Qué funciona hoy"
text = "Una lista clara de lo que está hecho y lo que falta"
anchor = "status"

[[extra.open.links]]
title = "Cómo construir el tuyo"
text = "Para ejecutarlo en una computadora, con o sin collar"
anchor = "build-your-own"
+++
