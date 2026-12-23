# Live demo guide: community map, lost reports, and safe zones

This guide is a script for showing the Internet of Dogs web map live to a
manager, a teammate, or a new contributor. No collar is needed: a simulator
drives the real backend (Elixir/Phoenix, TimescaleDB + PostGIS) with five
demo owners and ten pets in Buenos Aires, and the browser shows the same web
map a real owner uses. The short version is in the README's
[Try the live simulation](../README.md#try-the-live-simulation); the
reference for everything shown here is
[backend/README.md](../backend/README.md#live-map). The platform operator's
view of the same demo is in
[Showing the Platform Admin console](#showing-the-platform-admin-console-admin).

## Prerequisites

- Docker with Docker Compose v2 (the commands below use
  `docker compose up --wait`).
- Python 3. The simulators use only the standard library: there is nothing
  to `pip install`.
- A browser with internet access: the page loads Leaflet 1.9.4 from
  `unpkg.com` and OpenStreetMap raster tiles from `tile.openstreetmap.org`.
- Host ports `8080` (API and web map) and `5432` (PostgreSQL) free, or other
  ports set with `API_PORT` and `DB_EXTERNAL_PORT` (see
  [Troubleshooting](#troubleshooting)).

The first start pulls the TimescaleDB image and builds the API image, so run
it once before the meeting.

## Quick start

From the repository root:

1. Start the backend and TimescaleDB + PostGIS with demo mode and
   development sign-in on:

   ```sh
   cd backend
   DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
   ```

   `DEMO_MODE=true` adds the one-click demo logins to the web pages, and
   `DEV_AUTH_ENABLED=true` lets the simulator create and sign in to the demo
   accounts (`POST /api/v1/auth/dev-session`). Both are for local use only:
   the API refuses to start with either one and `APP_ENV=production`, where
   owners sign in only with Google or Apple
   ([oauth-setup.md](oauth-setup.md)). Omit `--build` on later runs if the
   backend code has not changed. `--wait` returns once both containers are
   healthy.

2. In the same `backend/` directory, start the community simulator:

   ```sh
   python3 scripts/simulate_community.py
   ```

   It prints the demo accounts, seeds them (see
   [Demo accounts](#demo-accounts)), and then uploads one GPS fix for every
   pet each tick until Ctrl+C. Useful flags (`--help` lists them all):

   | Flag | Default | Effect |
   | --- | --- | --- |
   | `--base-url URL` | `http://localhost:8080` | API to drive |
   | `--interval S` | `2.0` (`0` with `--verify`) | Seconds between ticks |
   | `--lost-at N` | `5` | Tick at which Coco is reported lost |
   | `--found-at N` | `15` | Tick at which Coco is marked found |
   | `--cycle N` | `30` | Repeat the lost/found story every N ticks; `0` runs it once (and Lola never goes missing) |
   | `--ticks N` | `0` (`--found-at` + 2 with `--verify`) | Stop after N ticks; `0` runs until Ctrl+C |
   | `--verify` | off | Bounded run with assertions (see [Pre-demo sanity checks](#pre-demo-sanity-checks-optional)) |

   With the defaults Coco is lost from tick 5 to tick 15 of every 30-tick
   cycle (about 20 s of every minute), and Lola is lost at ticks 20 to 25.
   For a slower story to narrate, try
   `python3 scripts/simulate_community.py --lost-at 10 --found-at 40 --cycle 60`
   (Coco stays lost for about a minute; Lola needs `--cycle` of at least
   `--found-at` + 12).

3. Open <http://localhost:8080/app>.

## Demo accounts

The simulator creates (or reuses) these owners and collars, as defined in
[`backend/scripts/simulate_community.py`](../backend/scripts/simulate_community.py):

| Owner | Login | Handle | Pet | Neighborhood | Sharing | Seeded safe zone |
| --- | --- | --- | --- | --- | --- | --- |
| Sofía | `sofia@demo.local` | `Sofi` | Luna | Bosques de Palermo | `Community`, ~150 m | Home, 320 m |
| | | | Milo | Palermo Soho (indoor cat) | `Private` | Home, 60 m |
| Mateo | `mateo@demo.local` | - | Rocky | Recoleta | `Community`, exact | Home, 260 m |
| | | | Nina | Plaza Francia | `Community`, ~150 m | Plaza Francia, 200 m |
| Valentina | `valentina@demo.local` | `Vale` | Coco | Parque Las Heras | `Community`, ~150 m; reported lost every cycle | Parque Las Heras, 200 m |
| | | | Lola | Alto Palermo | `Lost only`; reported lost at ticks 20 to 25 | Home, 150 m |
| Lucas | `lucas@demo.local` | - | Max | Puerto Madero | `Community`, exact | Home, 300 m |
| | | | Toby | Reserva Ecológica | `Community`, ~150 m | Reserva, 400 m |
| Camila | `camila@demo.local` | `Cami` | Kira | Parque Centenario | `Community`, ~150 m; naps in one 150 m cell | Parque Centenario, 280 m |
| | | | Simón | Caballito | `Private` | Home, 60 m |

Other owners see the pets of owners without a handle (`-`) by pet name only.

With `--with-admin` the simulator also seeds the platform admin
`admin@demo.local` ("Platform Admin", no pets) for the
[admin console](#showing-the-platform-admin-console-admin).

Demo accounts have no password. The simulator creates them, and signs in
to them, through the development sign-in (`POST /api/v1/auth/dev-session`,
which exists only with `DEV_AUTH_ENABLED=true`), and the web pages sign in
to them with one click (`POST /api/v1/auth/demo-login`, only with
`DEMO_MODE=true`). `DEMO_MODE=true` only adds those one-click demo logins and
the **Switch user** picker; the API refuses to start with `DEMO_MODE=true`
or `DEV_AUTH_ENABLED=true` and `APP_ENV=production`.

Setup is idempotent. Each run signs in the owners (creating them on the
first run), sets (or clears) their handles, reuses the `demo-*` collars with a freshly rotated
token, restores the sharing settings above, creates the safe zone if a pet
has none, clears any lost report left behind, and puts every pet back in
`normal` tracking mode. Restarting the simulator therefore undoes most
changes made by hand during a demo, but not devices or safe zones you
added.

## Guided walkthrough

Sofía is a good first viewer: she sees six of the other owners' pets.
To show two owners side by side, sign in to the second one in another
browser or a private window (the session is a cookie, one per browser
profile).

### 1. One-click login and Switch user

- Without a session the page shows the public **Community Lost & Found**.
  Click **Sign in**: the sign-in screen has a **Demo accounts** section
  (marked `DEMO_MODE`) listing Camila, Lucas, Mateo, Sofía, and Valentina, each with 2 pets.
- Click **Sofía**. This is a `POST /api/v1/auth/demo-login` with her email
  only (no password; the route exists only with `DEMO_MODE=true`): the
  server sets the HttpOnly `pt_session` cookie, and the page never sees the
  session token.
- The account bar shows "Signed in as Sofía", her **Community handle**
  (`Sofi`), **Sign out**, and the **Switch user** picker. Switching closes
  the WebSocket and clears every device, trail, zone, alert, and community
  pet before the next owner's data loads.

### 2. Owner isolation and location privacy (P0)

- **Devices** lists only Sofía's Luna and Milo (Milo carries a `Private`
  chip). Every dashboard REST and WebSocket endpoint requires a session and
  returns only that owner's devices; another owner's device answers `404`.
  Switch to Mateo and the list becomes Rocky and Nina.
- Other owners' shared pets appear in teal, and in the **Community pets**
  list in the sidebar:
  - approximate pets (Nina, Coco, Toby, Kira) as a teal paw pin inside a
    dashed ~150 m circle, drawn below the safe zones so it never looks like
    one;
  - exact pets (Rocky, Max) as a solid teal pin.
- Popups are read-only: the pet's name, the owner's handle (Coco and Kira
  show `Vale` and `Cami`; Rocky, Nina, Max, and Toby are shown by name
  only, because Mateo and Lucas set no handle), the status, "Updated ...
  ago", and a **Center** button.
- What Sofía does not see: Milo and Simón (`Private`), Lola (`Lost only`
  and not reported lost), and her own Luna, which is in her **Devices**
  list, not the community layer.
- An approximate pin does not follow the pet. It sits at a static anchor in
  the pet's 150 m cell and only moves, with a new "Updated ... ago", when
  the pet enters another cell. Kira naps inside one cell: her pin never
  moves, and the server sends no new community frames for her while she
  stays there (the simulator's `--verify` checks for duplicate frames).
  Switch to Camila to see Kira's real position move by a few metres while
  everyone else sees the same anchor.
- Change the settings live. As Sofía, select Luna and use **Community map
  sharing** in the inspector: **Private** removes her from other owners'
  maps, and **Community** with **Approximate location (~150 m)** turned off
  shows her exact position. Open **Community handle**, change or clear
  `Sofi`, and **Save**: other owners see the new handle, or Luna's name
  alone. Restarting the simulator restores the seeded settings.

### 3. Explicit lost reports

A lost report is separate from the private `Live` tracking mode: only an
explicit **Report Lost** shares a pet's exact position.

- As Sofía, wait for Coco's report (tick 5 of each cycle). Coco becomes a
  pulsing red pin at the exact position, drawn above Sofía's own markers,
  and a "Lost pet alert: Coco (Vale)" toast appears (plus a desktop
  notification if alerts are turned on with the bell in the header). The
  **Community pets** list shows it first with a "1 lost" badge. At tick 15
  Coco is found and returns to an approximate pin.
- Lola is `Lost only`: she appears on other owners' maps only while
  reported lost (ticks 20 to 25), as a red exact pin, and then disappears.
- The map chips filter the layer: **Community** (with a count) shows or
  hides it, and **Lost only** (with a count of lost pets) shows only the
  pets reported lost.
- `Live` is not lost: select Luna and set **Tracking mode** to **Live**.
  The inspector shows a "LIVE TRACKING" banner ("Reporting every ... ·
  private, does not report Luna lost"), and other owners still see Luna
  approximate and not lost. Set it back to **Normal**.
- Report a pet lost by hand: select Luna and click **Report Lost**. The
  confirmation explains that for the next 24 hours anyone will see Luna's
  exact location on the public Lost & Found map, and that the collar
  switches to Live tracking.
  After confirming, the control shows the report's expiry and **Mark as
  Found**. Switch to Mateo to see Luna as a red pin with a "Lost pet
  alert: Luna (Sofi)" toast, then switch back and click **Mark as Found**:
  Luna returns to an approximate pin and her collar to `normal`. Trying
  **Report Lost** on Milo explains that a `Private` pet stays hidden even
  while reported lost.

Leave Coco and Lola to the simulator and use Luna for manual reports.

### 4. Circular and polygon safe zones

- Select Luna and click **Safe Zone** (the **+** button above the inspector's
  safe zone list). The editor card offers a **Circle | Polygon** switch. A
  circle is a center (click the map or drag the pin) and a radius (slider
  from 25 m to 2 km, or type up to 100000 m).
- Switch to **Polygon** and click four points in a Z (top left, top right,
  bottom left, bottom right). Two edges cross, so the outline turns red with
  "The outline crosses itself. Drag a point to untangle it." under the form,
  and the zone cannot be saved. This check runs in the browser before
  anything is sent.
- Drag a point to untangle the shape, or click **Clear points** and draw a
  concave shape such as an L. Finish it by clicking the first point or
  **Close shape**, name it, and click **Save zone**. The server validates
  the ring again and stores it in PostGIS as `GEOGRAPHY(POLYGON, 4326)`;
  any `400` it returns is shown in the same place. Once a shape is closed,
  drag a point to move it, click **+** on an edge to insert one, and
  right-click a point to remove it.
- Each zone row shows its shape (`Polygon · 6 vertices`, `320 m radius`) and
  status, with buttons to focus, edit (the shape is locked when editing),
  pause or resume (a paused zone is "Paused · not monitored"), and delete.
- Tip: draw the polygon over only part of Luna's walk. Her next laps cross
  its boundary and raise alerts (see the next step).

### 5. History playback and live alerts

- Select a device and click **History** in the map toolbar, next to
  **Live** (it is enabled once a device is selected). History mode hides
  the community layer. Pick a range (**1h**, **6h**, **24h**, **7d**, or a
  custom range), read the route stats, and replay it at 1x, 4x, or 10x with
  the scrubber. Click **Live** to return.
- Switch to Valentina for alerts. When Coco is reported lost it wanders out
  of its "Parque Las Heras" zone, which raises a red "Left safe zone" alert
  (`exited_safe_zone`); once found it walks back in and raises a green
  "Back in safe zone" alert (`entered_safe_zone`). Lola does the same with
  her "Home" zone. Alerts arrive over the account WebSocket
  (`/api/v1/ws`) as they are created, newest first.

### 6. Optional: a brand-new collar

Click **Add device**, enter a pet name, and click **Generate ID** and
**Create device**. The "Device created" dialog shows the device token
(only once) and a ready-to-copy `simulate_collar.py` command with
`--device-id`, `--device-token`, `--session-token "$INTERNET_OF_DOGS_SESSION"`
(the note under it shows the `curl` demo login that sets the variable) and
`--interval 1` (`--base-url` is added when the page is not on
`http://localhost:8080`). Run it from `backend/` to watch the new collar
walk out of a 150 m safe zone in central Buenos Aires and back in, raising
alerts, before the script runs the rest of its collar protocol checks
against it. New pets are `Lost only` by default, so other owners do not
see it.

The new device stays in that demo account. Delete it (**Delete device** in
the inspector) or reset the database before running
`simulate_community.py --verify` again, which expects exactly two devices
per demo owner. See [Collar simulator](../backend/README.md#collar-simulator)
for everything it checks.

## Showing the Platform Admin console (/admin)

The same demo also shows the platform operator's side: a fleet-wide console
at `/admin`, open only to platform admins (see
[Platform admin](../backend/README.md#platform-admin)). Admin rights come
only from `ADMIN_EMAILS`, so start the stack with the demo admin listed and
let the simulator seed it. From `backend/`:

```bash
DEMO_MODE=true DEV_AUTH_ENABLED=true ADMIN_EMAILS=admin@demo.local \
  docker compose up --build -d --wait
python3 scripts/simulate_community.py --with-admin --lost-at 10 --found-at 40 --cycle 60
```

`--with-admin` adds `admin@demo.local` ("Platform Admin", no pets) to the
five owners, and the slower story keeps Coco
reported lost for a minute of every two (ticks 10 to 40 of each 60-tick
cycle). If the stack is already running without `ADMIN_EMAILS`, run the
first command again: the restarted API promotes the existing account.

Open <http://localhost:8080/admin> and click **Platform Admin** under
**Demo admin**. On the live map the demo admin is listed first, with an
**Admin** badge, and its account bar has an **Admin** link to the console.
Signing in to `/admin` as any other demo owner shows a "403 — Platform
admin access required" card instead.

A 30-second walkthrough:

1. **KPIs.** The top row counts the whole platform: on a fresh database, 6
   members (1 admin) and 10 online collars, plus lost pets, unacknowledged
   alerts and failed deliveries. **Auto-refresh** (on) updates them every
   15 seconds.
2. **Fleet Map.** Every collar at its real last position, colored by status
   (online, stale, offline): the exact positions the community map only
   shows approximately, which is why this view is admin-only. Once Coco is
   reported lost it is drawn on top in a pulsing red halo; the **Lost only**
   chip leaves just the lost pets. Clicking a marker opens the collar's
   details.
3. **Members.** Type `vale` in the search box and open Valentina: her pets,
   sessions, and the **Promote to admin** and **Revoke all sessions**
   actions. Then open Platform Admin and click **Demote to owner**: the API
   refuses with "Cannot remove the last admin account" (`409`), and nothing
   changes.
4. **Pets & Clear Lost.** While Coco is lost, click the **Lost pets** KPI:
   **Pets & Collars** lists only the lost pets, Coco first. Open it, read the
   "Reported lost" banner (since when, and when the report expires), and
   click **Clear lost report**, then confirm. Coco's collar goes back to
   `normal` tracking, and the change reaches Valentina's live map and every
   other owner's community map at once: in a second browser signed in as
   Sofía, Coco's red pin turns back into an approximate one. The simulator
   reports Coco lost again in the next cycle; its own "found" step then
   changes nothing.
5. **Audit Log.** The action is at the top: `admin@demo.local`, "Cleared the
   lost report of Coco · tracking mode back to normal", and a link to the
   collar. Every role change, session revocation, cleared lost report and
   delivery retry is recorded here; reads and refused actions are not.

The **Deliveries** tab lists failed (dead-lettered) Web Push and webhook
deliveries, with a **Retry** button on each. The demo owners have no
webhooks or push subscriptions, so it stays empty unless you add some.

## Pre-demo sanity checks (optional)

Run these from `backend/` before starting the continuous simulator, not
while it runs: both scripts upload fixes and watch the WebSocket, and a
second simulator rotating the demo tokens breaks the predictions.

- The community scenario, as every owner, in a few seconds:

  ```sh
  python3 scripts/simulate_community.py --interval 0 --verify
  ```

  It runs 17 ticks and checks tenant isolation, what each owner's community
  map shows (approximate anchors, Coco lost and found, `?lost_only=true`),
  the community handles, that no private field leaks, and that Sofía's
  WebSocket gets exactly one community frame per published change. It also
  prints whether `DEMO_MODE` is on (`GET /api/v1/auth/demo-accounts`) and
  ends with `PASS: community map verified for 5 owners and 10 pets`.

- The adversarial privacy probe (P0 of
  [research/location-privacy.md](../research/location-privacy.md)):

  ```sh
  python3 scripts/privacy_probe.py --verify
  ```

  It attacks the community map the way a scraper would and exits 1 if any
  probe fails (see [Community privacy probe](../backend/README.md#community-privacy-probe)).
  Run it on a quiescent stack, before the community simulator. It leaves its
  probe owners and pets in the database, and those pets (named `Probe ...`)
  then appear in the **Community pets** list, so reset the stack afterwards
  (`docker compose down -v`, then start again) for a clean demo.

## Stopping and resetting

- **Ctrl+C** stops the simulator. Any pet it reported lost is marked found,
  which also puts its collar back in `normal` tracking mode. Reports and
  modes you changed by hand are cleared at the next simulator start.
- `docker compose down` stops the containers and keeps the demo database
  for the next run.
- `docker compose down -v` stops the containers and deletes the database
  volume, wiping every demo account, pet, zone, and alert.

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `docker compose up` fails because port `8080` or `5432` is already allocated | Use other host ports: `API_PORT=18080 DB_EXTERNAL_PORT=15432 DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait`, then `python3 scripts/simulate_community.py --base-url http://localhost:18080`, and open <http://localhost:18080/app>. |
| The sign-in screen says "No demo accounts yet" | Start `python3 scripts/simulate_community.py` first, then reload the page (the list loads when the sign-in screen opens). |
| No **Demo accounts** section and no **Switch user** picker | The API runs without `DEMO_MODE`, so the web pages only offer Google and Apple sign-in: restart with `DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up -d --wait`. |
| The simulator fails with `POST /api/v1/auth/dev-session returned 404: development sign-in is off` | The API runs without `DEV_AUTH_ENABLED=true`: restart with `DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up -d --wait`. |
| The API exits with `Invalid configuration: DEMO_MODE must not be enabled when APP_ENV=production` (or `DEV_AUTH_ENABLED must not be enabled ...`) | Demo mode and development sign-in are for local use only: unset `APP_ENV` (check `backend/.env`). |
| The simulator fails with `FAIL: GET http://localhost:8080/health failed: ...` | The stack is not up, or it listens on another port: check `docker compose ps` and pass `--base-url`. |
| The simulator fails with `hardware_id demo-... is registered to another account` | The database holds conflicting data from other runs: reset it with `docker compose down -v` and start again. |
| The map is blank or has no tiles | The browser needs internet access to `unpkg.com` (Leaflet) and `tile.openstreetmap.org` (tiles); check the network, proxy, or content blockers. |
| The simulator warns `admin@demo.local is a regular owner`, or `/admin` shows "403 — Platform admin access required" for it | The API runs without `ADMIN_EMAILS=admin@demo.local`. Restart it with `DEMO_MODE=true DEV_AUTH_ENABLED=true ADMIN_EMAILS=admin@demo.local docker compose up -d --wait`: the existing account is promoted at startup. Removing the email later never demotes it. |
| `/admin` says "No demo admin yet" | Run `python3 scripts/simulate_community.py --with-admin` (with the API started as above), then reload the page. |
| `simulate_community.py --verify` fails after a demo | Something changed by hand is still there (for example an extra device in a demo account). Delete it or run `docker compose down -v`, and do not run `--verify` while the continuous simulator runs. |
