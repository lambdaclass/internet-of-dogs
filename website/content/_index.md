+++
title = "Internet of Dogs"
description = "An open GPS tracker for dogs with a pet community behind it: live location, safe zones, and lost-pet alerts, private by default and with no mandatory subscription. Join the waitlist."
template = "index.html"

[extra]
status_line = "Prototype · not on sale yet"
headline = "An open GPS tracker with a pet community behind it"
lede = "See where your dog is, and have neighbors to help if they ever go missing. We are building a pet community, and the whole thing is open."

# The hero illustration: a made-up neighborhood, drawn in templates/components.html.
[extra.map]
alt = "Illustration of a neighborhood map. Two dogs, Luna and Toby, appear inside dashed circles that mark an approximate area. A third dog, Coco, is reported lost and appears as a highlighted pin at an exact spot."
caption = "Illustration of the community map. Dashed circles are approximate areas of about 150 m; the highlighted pin is a dog reported lost, at its exact location."
lost = "lost"

[extra.why]
title = "A community for pets, and all of it open"
lede = "Most GPS trackers stop at your phone. This one also connects the owners around you, without making your dog's walks public."

[[extra.reasons]]
title = "Neighbors who can help"
text = "Join the neighborhood pet map and your dog shows at an approximate spot, within about 150 m. Until you join, your dog stays hidden unless you report them lost. A lost report shares the exact location, so other owners can help bring them home."

[[extra.reasons]]
title = "Open and yours to keep"
text = "The collar's software, the server, and the app are open today, and we publish the hardware designs as we make them: no black box and no mandatory vendor subscription. If a company changes its prices or shuts down its servers, your tracker does not become e-waste, because anyone can run the service."

[[extra.reasons]]
title = "Private by default"
text = "Your home and daily walks stay yours. Other owners cannot see where your dog is unless you choose to share it, and the community map never shows your walk history."

[extra.overview]
title = "What the collar and the app do"
lede = "A small device on the collar, and an app with a map."

[[extra.features]]
title = "Live location and walk history"
text = "See your dog on the map, and look back at past walks and routes."

[[extra.features]]
title = "Safe zones and alerts"
text = "Mark places like your home or yard, and get an alert when your dog leaves or comes back, or when the collar's battery runs low."

[[extra.features]]
title = "Lost mode and community map"
text = "Report your dog lost, and other owners see an alert and the exact location until you mark them found or the report expires."

[[extra.features]]
title = "Careful with the battery"
text = "The collar sleeps between updates and checks in less often while your dog rests. We have not measured battery life on real hardware yet, so we do not quote a number."

[extra.prototype]
title = "Where we are today"
paragraphs = [
  "This is a prototype, not a product you can buy yet. The app works with simulated collars, and a collar built on a development kit has done its first walk on battery, sending its location over the mobile network.",
  "The development kit is too bulky for everyday wear. A compact, weatherproof collar unit is planned for a later hardware milestone (H2), followed by field trials.",
  "For now the app runs in the browser and shows alerts only while it is open. The collar also needs a mobile data plan, from a carrier of your choice.",
]
image_alt = "Concept render of a black, rounded rectangular enclosure labeled “LILYGO T-SIM7080G-S3, 18650 battery, PETG case”, with a USB-C port, a light-gray square window, and strap slots."
image_caption = "Concept render, not a photograph: the case for our development kit. It has not been printed yet, and it is not the final collar."

# The waitlist form. Where it submits is `waitlist_url` in config.toml; while that
# is empty, submitting shows `not_connected` plus a link to the repository.
[extra.waitlist]
title = "Want one for your dog?"
lede = "There is nothing to buy yet. The waitlist is for hearing from us when there is a collar to try."
email_label = "Email"
email_placeholder = "you@example.com"
not_connected = "The waitlist form is not connected yet. It does not save or send your email, so you are not on a list. To hear when it opens,"
not_connected_link = "watch the repository on GitHub"

[extra.open]
title = "Built in the open"
text = "We build all of this in public, including the parts that do not work yet. Anyone can see how it is made, check how location data is handled, or build their own."

# Rows of the "Built in the open" index. `anchor` is a section id on the /build/ page.
[[extra.open.links]]
title = "How it works"
text = "The four parts of the system, and how we check them"
anchor = "architecture"

[[extra.open.links]]
title = "What works today"
text = "A plain list of what is done and what is pending"
anchor = "status"

[[extra.open.links]]
title = "Build your own"
text = "Run it on your computer, with or without a collar"
anchor = "build-your-own"
+++
