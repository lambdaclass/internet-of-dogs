+++
title = "Internet of Dogs"
description = "Collar GPS de código abierto para seguir los paseos en familia, con zonas seguras, un mapa del barrio y privacidad por defecto. Sin suscripción obligatoria."
template = "index.html"

# Local concept photography, not the final hardware design.
[extra]
headline = "Tu perro,\nsiempre cerca."
lede = "Un collar GPS para seguir sus aventuras en vivo y saber en familia cuándo vuelve a casa."
announce = "Collar GPS para perros"

[extra.nav]
demo = "Cómo funciona"
collar = "El collar"
privacy = "Privacidad"
faq = "Preguntas"
developers = "Para desarrolladores"
sign_in = "Ingreso usuarios"
tagline = "Que explore. Que disfrute. Que vuelva a casa."

[extra.hero]
photo = "portrait"
alt = "Luna, una golden retriever con un collar naranja y un módulo GPS negro. Imagen conceptual."
pet = "Luna"
chip_live = "En vivo"
chip_zone = "Volviendo a casa"
watch_demo = "Ver el paseo"

[extra.strip]
items = ["Ubicación en vivo", "Sin suscripción obligatoria", "Privado por defecto", "Código abierto"]

[extra.product]
title = "Más libertad para explorar."
note = "Diseño conceptual del collar"
cta = "Conocer el collar"
[[extra.product.features]]
photo = "collar"
alt = "Collar de cinta naranja con módulo GPS de color grafito y una pequeña luz en el frente."
title = "Cada paseo en el mapa"
text = "El GPS ubica a tu perro. El collar usa la red celular para mostrar el recorrido en la aplicación."
[[extra.product.features]]
photo = "door"
alt = "Luna espera en la puerta de casa con el collar naranja."
title = "Un aviso al llegar"
text = "La casa y el patio pueden marcarse como zonas seguras. Cuando tu perro entra o sale, llega un aviso al celular."
[[extra.product.features]]
photo = "nap"
alt = "Luna duerme sobre una manta amarilla."
title = "Ahorro de batería"
text = "Cuando tu perro descansa, el collar espacia las actualizaciones para ahorrar energía."

[extra.demo]
replay = "Volver a ver"
title = "¿Cuándo llega"
answer = "Luna?"
lede = "Luna vuelve con su paseador. Desde casa, su familia sigue el recorrido en el celular."
map_alt = "Ilustración animada del mapa de un barrio. Una perra llamada Luna juega en la plaza con su paseador y después vuelve por las calles hasta su casa, donde la espera su familia. Un teléfono al lado del mapa muestra el mismo puntito en movimiento."
play = "Reproducir"
pause = "Pausar"
pet = "Luna"
home = "Casa"
park = "Plaza"
chat_q = "¿Cuándo llega Luna?"
chat_a = "Ya está llegando"
status_park = "En la plaza, con el paseador"
status_coming = "Volviendo a casa"
status_home = "En casa"
sheet_park = "Hace 2 segundos"
sheet_coming = "A pocas cuadras"
sheet_home = "Llegó recién"
notif_title = "Luna llegó a casa"
notif_text = "Zona segura · Ahora"
family_photo = "phone"
reunion_photo = "reunion"
reunion_alt = "Luna corre hacia su dueño y se acurruca en sus brazos."
reunion_caption = "Luna llegó a casa."

[[extra.demo.steps]]
title = "En la plaza"
text = "Mientras tu perro pasea con quien lo cuida, la aplicación muestra dónde están."

[[extra.demo.steps]]
title = "Ya está llegando"
text = "El puntito se mueve por el mapa, cuadra por cuadra, camino a casa."

[[extra.demo.steps]]
title = "En casa"
text = "Cuando tu perro entra a la zona segura que rodea la casa, el teléfono le avisa a la familia."

# Enlaces al mapa público de perros perdidos y encontrados de la aplicación, que no pide cuenta.
[extra.lost_found]
hero = "¿Perdiste o encontraste un perro?"
title = "¿Perdiste o encontraste un perro?"
lede = "Publicalo en el mapa comunitario, con fotos y el lugar. Cualquiera puede mirar y ayudar, sin cuenta y sin collar."
lost = "Se perdió mi perro"
found = "Encontré un perro perdido"
map = "Ver mapa comunitario"

# Lo que ven los demás dueños, según cada opción para compartir.
[extra.privacy]
title = "Su ubicación es cosa de familia."
lede = "¿Qué ve un vecino en el mapa? Depende de lo que decida compartir cada familia."
viewer = "Lo que ve un vecino"
hidden = "Luna no aparece en el mapa del barrio"
approx = "Luna ~150 m"
exact = "Luna · ubicación exacta"

[[extra.privacy.options]]
key = "lost_only"
label = "Solo en familia"
badge = "Por defecto"
text = "La ubicación de Luna queda en la familia, fuera del mapa del barrio."

[[extra.privacy.options]]
key = "community"
label = "En el mapa de mascotas"
badge = ""
text = "Los vecinos ven una zona aproximada de unos 150 m, nunca el punto exacto ni el historial de paseos."

[[extra.privacy.options]]
key = "help"
label = "Al pedir ayuda"
badge = ""
text = "Con un reporte, cualquiera puede ver la ubicación exacta en el mapa comunitario para ayudar a que tu perro vuelva a casa, hasta que aparece o el reporte vence."

[extra.open]
title = "Un collar que realmente es tuyo."
lede = "Sin suscripción obligatoria del fabricante. El collar necesita un chip con datos. El código es abierto y cualquier persona puede revisar cómo funciona o montar su propio servidor."

[extra.faq]
title = "Preguntas frecuentes"

[[extra.faq.items]]
q = "¿Ya se puede comprar?"
a = "Todavía no. Las imágenes muestran una propuesta de diseño. El aspecto del collar puede cambiar antes de las primeras pruebas."

[[extra.faq.items]]
q = "¿Hay una cuota mensual?"
a = "No hay suscripción obligatoria del fabricante. El collar usa la red celular, así que necesita un chip de datos de la operadora que se prefiera."

[[extra.faq.items]]
q = "¿Quién puede ver dónde está mi perro?"
a = "Solo su dueño, salvo decisión contraria. En el mapa de mascotas del barrio, un perro aparece en un punto aproximado de unos 150 m, y la ubicación exacta es pública solo mientras se pide ayuda con un reporte de perro perdido."

[[extra.faq.items]]
q = "¿Cuánto dura la batería?"
a = "Todavía no medimos la autonomía en hardware real, así que no damos una cifra. El collar duerme entre una actualización y otra, y se reporta menos seguido mientras tu perro descansa."

[[extra.faq.items]]
q = "¿Qué significa que sea abierto?"
a = "El software del collar, el servidor y la aplicación ya están publicados, y los diseños de hardware se publican a medida que los hacemos. Cualquiera puede leerlos, repararlos o poner en marcha el servicio."

[extra.waitlist]
photo = "sofa"
photo_alt = "Luna le da un beso a su dueña en el sillón."
title = "Una nueva forma de estar cerca."
lede = "La lista de espera todavía no abrió. Mientras preparamos las primeras pruebas, compartimos los avances en el blog."
updates = "Ver los avances"
open_lede = "Un aviso por correo cuando haya un collar para probar."
join = "Quiero participar"
email_label = "Correo electrónico"
email_placeholder = "nombre@ejemplo.com"
+++
