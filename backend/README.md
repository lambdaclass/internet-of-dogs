# pet-tracker backend (prototype)

Telemetry backend for the pet-tracker GPS collar. It ingests GPS fixes (one
at a time or in batches from the collar's offline queue), stores them in a
TimescaleDB hypertable, evaluates circular safe zones with PostGIS, raises
alerts when a pet leaves or re-enters a zone or the battery runs low, and
serves latest position, history, and alerts over a JSON API. Each collar
authenticates with its own device token and receives its remote configuration
(tracking mode and intervals) in every upload response. Pet owners have
accounts: every dashboard endpoint requires an owner session and only ever
shows that owner's devices. Owners can also share their pets on a community
map, at an approximate position (about 150 m) or, while a pet is lost, at its
exact position. Changes are pushed live over WebSockets, and a built-in
OpenStreetMap web map shows the collars in real time. Every alert is also
delivered outside the dashboard, at least once and keyed by the alert id:
to the owner's browsers through Web Push (VAPID, RFC 8291 encryption) and to
the owner's webhooks as JSON signed with HMAC-SHA256, with retry backoff and
a dead-letter state (see [Alert delivery](#alert-delivery-web-push-and-webhooks)).

The collar-backend wire contract (request and response formats, the
piggybacked `config`, `DeviceConfig` bounds and rules, battery tiers, and the
status codes) is specified once, in
[../protocol/README.md](../protocol/README.md). Its golden vectors
(`protocol/vectors/*.json`) are read by this backend's `gleam test`
(`test/pet_tracker/protocol_vectors_test.gleam`) and by the firmware's
`cargo test`, so neither side can change the contract alone. The sections
below describe the backend's half (see [Telemetry ingestion](#telemetry-ingestion)
and [Device configuration](#device-configuration)).

- **Language/runtime:** [Gleam](https://gleam.run) on the BEAM (Erlang/OTP 28)
- **HTTP:** `mist` + `wisp`; WebSockets via `mist`, fanned out by a supervised
  OTP PubSub actor
- **Web map:** static HTML/CSS/JS served from `priv/static/`, using Leaflet
  1.9.4 and OpenStreetMap tiles (no Node.js or build step)
- **Database:** PostgreSQL 17 + TimescaleDB + PostGIS
  (`timescale/timescaledb-ha:pg17-all`) through `pog`

## Prerequisites

- Docker with Docker Compose v2

No local Gleam or Erlang installation is required: building, testing, and
running all happen in containers. The collar simulator needs `python3`
(standard library only).

## Quickstart

```sh
cd backend
docker compose up --build        # add -d to run in the background
```

On startup the API applies any pending database migrations (see
[Database migrations](#database-migrations)) before it starts listening, so the
schema is always current once it reports healthy. When both services are
healthy:

```sh
curl http://localhost:8080/health
# {"status":"ok","database":"connected"}
```

Then open the live map at <http://localhost:8080/>.

Stop the stack with `docker compose down`, or `docker compose down -v` to also
delete the database volume.

### Configuration

Compose reads these optional variables from the shell or a `backend/.env` file:

| Variable | Default | Purpose |
| --- | --- | --- |
| `API_PORT` | `8080` | Host port for the API |
| `DB_EXTERNAL_PORT` | `5432` | Host port for PostgreSQL |
| `POSTGRES_USER` / `POSTGRES_PASSWORD` / `POSTGRES_DB` | `pet_tracker` / `pet_tracker_dev` / `pet_tracker` | Database credentials, shared by `db` and `api` |
| `DB_POOL_SIZE` | `10` | Connection pool size |
| `SECRET_KEY_BASE` | insecure development value | Wisp signing key and the key of the community map's location fuzzing. Set a long random value outside local development |
| `APP_ENV` | `development` | `production` refuses to start unless `SECRET_KEY_BASE` is set, at least 32 characters long, and not the development value, and makes `COOKIE_SECURE` default to `true` |
| `DEMO_MODE` | `false` | `true`/`1` or `false`/`0`. Reported by `GET /api/v1/auth/me`; enables `GET /api/v1/auth/demo-accounts` (one-click demo logins and the user switcher in the web map). Refused with `APP_ENV=production` |
| `COOKIE_SECURE` | `true` when `APP_ENV=production`, else `false` | `true`/`1` or `false`/`0`. Adds `Secure` to the session cookie (needed behind HTTPS) |
| `VAPID_PUBLIC_KEY` / `VAPID_PRIVATE_KEY` | unset | The Web Push key pair, unpadded base64url: the 65-byte uncompressed P-256 public point and the 32-byte private scalar. Set both or neither; the public key must belong to the private key. Unset outside production: a random pair at every start (browsers must subscribe again after a restart). Unset with `APP_ENV=production`: Web Push is disabled (`503`), webhooks still work |
| `VAPID_SUBJECT` | `mailto:alerts@pet-tracker.local` | Contact sent to push services in every VAPID JWT (`sub`); must start with `mailto:` or `https://` |
| `DELIVERY_RETRY_BASE_MS` | `2000` | First retry delay of an alert delivery (`50..60000`); each retry doubles it, up to 5 minutes |
| `DELIVERY_MAX_ATTEMPTS` | `5` | Attempts per delivery before it is dead lettered (`1..20`) |
| `DELIVERY_POLL_MS` | `1000` | How often the delivery worker looks for due retries and leftover deliveries (`50..60000`) |
| `ALLOW_INSECURE_DELIVERY_URLS` | `true` unless `APP_ENV=production` | `true`/`1` or `false`/`0`. Whether webhook URLs and push endpoints may use `http://`; when `false` they must use `https://` |

The API itself reads `PORT`, `DB_HOST`, `DB_PORT`, `DB_NAME`, `DB_USER`,
`DB_PASSWORD`, `DB_POOL_SIZE`, `SECRET_KEY_BASE`, `APP_ENV`, `DEMO_MODE`,
`COOKIE_SECURE`, and the delivery variables above. Empty values count as
unset. An invalid value (for example `DEMO_MODE=yes`, a VAPID key of the wrong
size, or only one of the two VAPID keys) or a failed production check stops
the API with exit status 1 and an `Invalid configuration: ...` message.
Outside production an unset `SECRET_KEY_BASE` is replaced by a random key at
every start, which also changes every approximate community position.

To create a permanent VAPID key pair with OpenSSL:

```sh
openssl ecparam -name prime256v1 -genkey -noout -out vapid.pem
# VAPID_PRIVATE_KEY: the 32-byte scalar inside the SEC1 DER encoding
openssl ec -in vapid.pem -outform DER 2>/dev/null | tail -c +8 | head -c 32 \
  | base64 | tr '/+' '_-' | tr -d '=\n'; echo
# VAPID_PUBLIC_KEY: the 65-byte uncompressed point at the end of the public key DER
openssl ec -in vapid.pem -pubout -outform DER 2>/dev/null | tail -c 65 \
  | base64 | tr '/+' '_-' | tr -d '=\n'; echo
```

## Unit tests

The `test` stage of the Dockerfile checks formatting, compiles with
`--warnings-as-errors`, and runs `gleam test`. The build fails if any step
fails. `gleam test` includes the shared protocol vectors in
`../protocol/vectors/`, so the build context is the **repository root**
(`backend/Dockerfile.dockerignore` trims it to the backend sources and the
vectors). From the repository root:

```sh
docker build -f backend/Dockerfile --target test .
```

To iterate faster, mount the repository root into the Gleam image (so
`../protocol/vectors` resolves) and work in `backend/`:

```sh
# from the repository root
docker run --rm -v "$PWD":/repo -w /repo/backend ghcr.io/gleam-lang/gleam:v1.15.2-erlang-alpine gleam test
```

GitHub Actions (`.github/workflows/ci.yml`) runs this build on every pull
request and push to `main`. It also runs an end-to-end job that starts the
Compose stack, checks the migrated schema, checks that unauthenticated
dashboard requests get `401`, runs the collar simulator with `--verify-ws` as a
fixed owner account, runs the multi-user community simulator with `--verify`
(see [Community map demo](#community-map-demo)), runs
`scripts/verify_deliveries.py` against a fake receiver on the runner (with
`DELIVERY_RETRY_BASE_MS=150 DELIVERY_POLL_MS=100 DELIVERY_MAX_ATTEMPTS=3`, see
[Delivery end-to-end check](#delivery-end-to-end-check)), and restarts the API. After
the restart it confirms that migrations are idempotent and unauthenticated
requests still get `401`, then logs in as that owner and reads back the
devices the simulator registered. It also checks that
`/api/v1/auth/demo-accounts` answers `404` without `DEMO_MODE`, and the unit
job fails if any file in `priv/static/` mentions an HTML string sink
(`innerHTML`, `outerHTML`, `insertAdjacentHTML`).

## Collar simulator

`scripts/simulate_collar.py` drives the whole collar protocol against a running
stack, using only the Python standard library:

0. Owner accounts: unauthenticated or unknown-session requests to the
   dashboard endpoints (REST and WebSocket) get `401`. It registers Owner A
   (a unique generated email unless `--owner-email` is given) and checks
   `/auth/me` with the bearer token and with the `pt_session` cookie, a
   duplicate email (`409`, case-insensitive), invalid registrations (`400`),
   the same `401` for a wrong password and an unknown email, a second login, a
   cross-origin cookie logout (`403`), and logout (`204`, only that session
   ends). It also registers Owner B, another tenant, and checks that the
   collar's `ptk_` token is not accepted as an owner session.
1. Checks health and registers a device as Owner A (with a unique generated
   `hardware_id`, so repeated runs work), keeping the `device_token` that the
   API returns only once. A new device is shared with the community at an
   approximate position.
2. Token authentication: no token → `401`, a wrong token → `403` (single and
   batch uploads), an unknown device → `404`.
3. Creates a 150 m safe zone and sends 8 GPS points (3 inside, 3 outside, 2
   back inside) using `Authorization: Bearer`, a lowercase `bearer` scheme,
   and `X-Device-Token`. Asserts geofence status, the `exited_safe_zone` /
   `entered_safe_zone` alerts, and the config piggybacked on every response.
   Re-sending a point returns `409` with the config.
4. Remote configuration: invalid PATCHes (bounds, cross-field rules, wrong
   types, unknown fields, empty body) return `400` and change nothing; switching
   to `tracking_mode: "live"` bumps `config_version` (to `2` for a new device),
   and the next upload piggybacks the new config.
5. Battery: 19 % raises `low_battery`, a 22 % → 19 % wobble raises nothing
   (hysteresis), and 9 % raises `critical_battery`.
6. Batch upload: 2 new points plus 1 duplicate, out of order (`201`,
   `accepted: 2`, `duplicates: 1`, stored oldest first); the same batch again
   (`409`); a batch with one malformed point or no points (`400`, nothing
   stored).
7. Checks the latest position, history, and alert list (newest first).
8. Edits the safe zone (resize and rename, disable, enable) and acknowledges
   the low battery alert twice (idempotent).
9. Rotates the token: the old token gets `403`, the new one `201`.
10. Polygon safe zones, on a second (private) device it deletes at the end:
    invalid rings get `400` (unclosed, fewer than 4 entries, more than 256, a
    bowtie, collinear points, a repeated vertex, 180 degrees or wider, out of
    range, larger than half the Earth according to PostGIS, `radius_m` with
    `shape: "polygon"`, `vertices` on a circle). A concave L and a 0.2 degree
    ring across the antimeridian near Fiji, each sent clockwise and
    counter-clockwise, come back closed and counter-clockwise. For each, two
    points inside, one outside (in the L's notch, ~137 m from the boundary;
    at 179.5 degrees, ~42.6 km away) with `exited_safe_zone`, a late point
    inside with no alert, then `entered_safe_zone`. Moving a polygon's
    vertices resets its state (the next point is a baseline, not an exit), a
    rename does not, and circle fields or a shape change get `400`.

Around those steps it checks tenant isolation and the community map:

- After the walk, Owner B sees the pet in `GET /api/v1/community/pets` with
  only the public fields, `status: "community"`, at a position within 150 m
  of the real fix but not on it. Owner A does not see their own pet there.
  Box and circle filters match the reported position, never the real one, and
  invalid filters get `400`.
- In live mode Owner B sees the exact position with `is_lost: true`.
- Owner B gets `404` on every endpoint of Owner A's device (REST and the
  device WebSocket), exactly as for an unknown device, never sees it in
  `GET /api/v1/devices`, and changes nothing.
- Sharing: invalid `PATCH /sharing` bodies get `400`. `lost_only` keeps the
  lost pet visible, and `private` removes it from Owner B's map.

It exits `0` when every check passes and `1` on the first failure.

```sh
python3 scripts/simulate_collar.py                  # 0.3 s between points
python3 scripts/simulate_collar.py --interval 0     # as fast as possible
python3 scripts/simulate_collar.py --interval 1     # slow enough to watch on the live map
python3 scripts/simulate_collar.py --interval 0 --verify-ws   # also verify WebSocket events
python3 scripts/simulate_collar.py --base-url http://localhost:8080 \
  --device-name Luna --hardware-id collar-001
# Use a fixed owner account (registered on the first run, logged in afterwards):
python3 scripts/simulate_collar.py --owner-email me@example.com --owner-password 'correct horse'
# Drive a device created elsewhere (e.g. in the dashboard), as its owner:
python3 scripts/simulate_collar.py --device-id $DEVICE_ID --device-token ptk_... \
  --session-token pts_...
```

With `--device-id`, the simulator skips registration and token rotation, sends
its points after the device's latest one, and only checks what it created. The
device belongs to an owner, so pass that owner's `--session-token` (or
`--owner-email` and `--owner-password`). Pass `--device-token` if the device
has a token (`has_token: true`). The community checks that assume default
sharing settings only run for a device the simulator registered itself.

`--verify-ws` adds WebSocket checks. The simulator uses a small RFC 6455
client built on the Python standard library. It:

1. Opens `/api/v1/ws` as Owner A and as Owner B before registering the
   device, and `/api/v1/devices/:id/ws` (as Owner A) right after.
2. Runs the scenario above.
3. Creates a short-lived decoy device, adds a zone and a point to it, then
   deletes both.
4. Asserts that `/api/v1/ws` received every event for the device in order:
   `device_created` (without the token), `safe_zone_created`, one `telemetry`
   event per stored point (single and batch uploads, each identical to the
   REST response minus `config`, plus `type`, including the zone and battery
   alerts), `config_updated`, three `safe_zone_updated`, and two
   `alert_acknowledged`. It must also have received all five of the decoy's
   events, and no event may contain a device token.
5. Asserts that the device-scoped socket received this device's events and none
   of the decoy's. A final `ping` → `pong` round trip marks the end of its
   stream.
6. Asserts that Owner B's `/api/v1/ws` received only `community_pet_updated`
   and `community_pet_removed` frames with public fields: one update per
   upload and configuration or sharing change, approximate in normal mode
   and exact while lost, then a removal when the pet became private. For the
   decoy it must have received one update and one removal, and none of Owner
   A's private events.

In step 10 it also opens the polygon device's own socket and asserts that it
received exactly that device's events, in order and identical to the REST
responses: `device_updated`, every `safe_zone_created` / `safe_zone_updated`
(carrying the `shape` and the closed `vertices` ring), `telemetry` and
`safe_zone_deleted`.

## Live map

Open <http://localhost:8080/>. Without a session the page shows a sign-in
screen (**Sign in** or **Create account**: display name, email, and a password
of at least 8 characters) and opens no WebSocket. Signing in is a normal
`POST /api/v1/auth/login`, which sets the HttpOnly `pt_session` cookie; the
page never sees the session token. Then run the collar simulator as the same
owner to watch a pet move:

```sh
python3 scripts/simulate_collar.py --interval 1 \
  --owner-email me@example.com --owner-password 'correct horse'
```

The page is served by the Gleam application itself from `priv/static/`
(`index.html`, `styles.css`, and the ES modules `app.js`, `auth.js`,
`community.js`, `api.js`, ...). It loads Leaflet 1.9.4 from unpkg (pinned with
SRI hashes) and standard OpenStreetMap raster tiles, so the browser needs
internet access.

- **Account bar:** the signed-in owner's display name and **Sign out**. With
  `DEMO_MODE=true` it also has a **Switch user** picker listing the
  `@demo.local` accounts.
- **Connection indicator:** shows `Live`, `Reconnecting...` (exponential
  backoff from 0.5 s up to 10 s), `Offline` (browser offline) or `Signed out`.
- **Devices panel:** a card per device with a status badge (`Inside`,
  `Outside`, or `No fix`), battery, distance to the nearest safe zone (from a
  circle's center; for a polygon, `Inside` or the distance outside its
  boundary), and time of the last fix; `Private` and `Lost only` pets carry a chip. Click
  a card to select the device and zoom to it. `Follow` (on by default) keeps
  the selected device centered as fixes arrive; dragging the map turns it off.
- **Inspector** (selected device): tracking mode, intervals, **Community map
  sharing** (`Community`, `Lost only`, `Private`, plus **Approximate location
  (~150 m)**, saved with `PATCH /api/v1/devices/:id/sharing`), safe zones
  (`150 m radius` or `Polygon · 5 vertices`), token rotation, and deletion. Sharing changes made in another tab arrive as
  `device_updated` and update the controls live.
- **Map:** a colored marker per device with a details popup, the GPS trail,
  an accuracy ring, and safe zones: circles at their real radius and polygons
  along their vertices. A zone is green while its device is inside it and red
  while it is outside.
- **Safe zone editor** (**Safe Zone** in the inspector's zone list, or a
  zone's pencil button): a **Circle | Polygon** shape switch, which is locked when editing an
  existing zone. A circle is a center (click the map or drag the pin) and a
  radius. A polygon is drawn point by point: click the map to add points
  (**Add point at map center** works too), drag a point to move it, click
  **+** on an edge to insert one, right-click a point to remove it, and click
  the first point or **Close shape** to finish; **Undo point** and **Clear
  points** start over. The outline and the vertex count update live, and a
  ring that crosses itself, has too few points, repeats a point, has no area,
  or spans 180 degrees or more turns red with the reason under the form and
  cannot be saved. Errors the server returns (`400`) are shown in the same
  place. Polygons may cross the antimeridian. Editing a polygon loads its
  points and fits the map to them; saving sends only what changed.
- **Community layer:** other owners' pets from `GET /api/v1/community/pets`,
  kept live by `community_pet_updated` / `community_pet_removed`. An
  approximate pet is a teal paw pin inside a dashed ~150 m circle (drawn below
  the safe zones so it never looks like one); an exact pet is a solid teal
  pin; a lost pet is a pulsing red pin at its exact position, above your own
  markers, and its arrival raises a "Lost pet alert" toast (and a desktop
  notification when alerts are on). Popups are read-only: name, owner,
  status, and "Updated ... ago", with a **Center** button. The map toolbar
  has **Community** (show or hide the layer, with a count) and **Lost only**
  (with a count of lost pets) toggles, and the sidebar lists the same pets,
  lost first; clicking one turns `Follow` off and opens its popup. History
  mode hides the layer.
- **Live alerts:** newest first. `exited_safe_zone` alerts are red and
  `entered_safe_zone` alerts are green.

The first view fits your own pets and the community pets within about 5 km
of them, or the community pets when you have no fixes yet. If the page is
opened before anything has a position, it centers on the first safe zone,
fix or community pet that arrives.

Signing out (or switching demo user) closes the WebSocket, cancels any
reconnect, and clears every device, trail, zone, alert, inspector and history
state and community pet before the next owner's data loads. A `401` from any
request, or a WebSocket that cannot open while `/auth/me` answers `401`, means
the session ended: the page returns to the sign-in screen instead of
reconnecting forever.

On every (re)connect the page loads a full snapshot over REST: devices, safe
zones, the last 6 hours of history (at most 5000 points), recent alerts, and
up to 200 community pets. After that, WebSocket events keep it current. Events
that arrive while the snapshot loads are buffered and replayed. Every API
string is rendered with `textContent` or passed to Leaflet as a DOM node,
never as HTML. A Content Security Policy restricts scripts, styles, and images
to this server, unpkg, and the OpenStreetMap tile server.

### Community map demo

`scripts/simulate_community.py` seeds five demo owners in Buenos Aires, two
pets each, and keeps every collar reporting (standard library only):

```sh
DEMO_MODE=true docker compose up --build -d --wait
python3 scripts/simulate_community.py            # one tick every 2 s until Ctrl+C
```

| Login | Name | Pets |
| --- | --- | --- |
| `sofia@demo.local` | Sofía | Luna (community, ~150 m), Milo (private) |
| `mateo@demo.local` | Mateo | Rocky (community, exact), Nina (community, ~150 m) |
| `valentina@demo.local` | Valentina | Coco (community, ~150 m; gets lost), Lola (lost only) |
| `lucas@demo.local` | Lucas | Max (community, exact), Toby (community, ~150 m) |
| `camila@demo.local` | Camila | Kira (community, ~150 m), Simón (private) |

Every demo account uses the **local demo password `demo-pet-tracker`**. Open
<http://localhost:8080/>: with `DEMO_MODE=true` the sign-in screen lists the
demo accounts (one click performs a real login with that password) and the
account bar can switch between them. Without `DEMO_MODE`, sign in with the
email and password above.

Setup is idempotent: owners are registered or logged in, existing `demo-*`
collars are reused with a freshly rotated token, and sharing settings, one
safe zone per pet, and `normal` tracking mode are enforced. Coco switches to
`live` (Lost Pet) mode at tick 5 (`--lost-at`), wanders out of its safe zone,
and is found at tick 15 (`--found-at`); the story repeats every 30 ticks
(`--cycle`), and Lola (lost only) also goes missing at ticks 20 to 25 of each
cycle, appearing on other owners' maps only then. Pets left in `live` mode are
reset to `normal` on exit.

`--verify` runs 8 ticks without delay and checks, as every owner: each sees
exactly their own two devices; the community list holds other owners'
`community` pets (and `lost_only` pets only while lost) but never their own or
`private` ones; approximate pets are within 160 m of the real fix with
`approximate_radius_m: 150` and exact pets at the real fix; once Coco is lost
it is exact with `is_lost: true` and `?lost_only=true` lists only Coco among
the demo pets; and no community pet carries a private field. It also checks
`/api/v1/auth/demo-accounts` (listed with 2 pets each in demo mode, `404`
otherwise). It exits 0 on success and 1 on the first failure:

```sh
python3 scripts/simulate_community.py --interval 0 --verify
```

## WebSockets

| Endpoint | Receives |
| --- | --- |
| `ws://localhost:8080/api/v1/ws` | Every event about the owner's devices, plus community events about other owners' pets |
| `ws://localhost:8080/api/v1/devices/:id/ws` | Only events about device `:id`, which must belong to the owner |

Both endpoints require an owner session, checked before the upgrade, exactly
like the REST endpoints: `Authorization: Bearer pts_...` or the `pt_session`
cookie (browsers send it automatically). See
[Owner accounts](#owner-accounts).

```sh
# Any WebSocket client works, for example websocat:
websocat -H "Authorization: Bearer $SESSION_TOKEN" ws://localhost:8080/api/v1/ws
```

The first frame is always `{"type": "connected"}`. The subscription is active
before that frame is sent, so every change committed after it is delivered.
Clients that reconnect should reload state over REST once they receive
`connected`. Every later frame is one JSON event, sent only after the
database write has committed:

| `type` | Sent when | Payload |
| --- | --- | --- |
| `device_created` | `POST /api/v1/devices` | `{"type": "device_created", "device": <device>}` |
| `device_deleted` | `DELETE /api/v1/devices/:id` | `{"type": "device_deleted", "device_id": "<uuid>"}` |
| `safe_zone_created` | `POST /api/v1/devices/:id/safe-zones` | `{"type": "safe_zone_created", "safe_zone": <safe zone>}` |
| `safe_zone_updated` | `PATCH /api/v1/devices/:id/safe-zones/:zone_id` | `{"type": "safe_zone_updated", "safe_zone": <safe zone>}` |
| `safe_zone_deleted` | `DELETE /api/v1/devices/:id/safe-zones/:zone_id` | `{"type": "safe_zone_deleted", "device_id": "<uuid>", "safe_zone_id": "<uuid>"}` |
| `config_updated` | `PATCH /api/v1/devices/:id/config` | `{"type": "config_updated", "config": <device config>}` |
| `telemetry` | Each point stored by `POST /api/v1/telemetry` or `POST /api/v1/telemetry/batch` | `{"type": "telemetry", "telemetry": {...}, "geofence_status": [...], "alerts_triggered": [...]}` |
| `alert_acknowledged` | `POST /api/v1/devices/:id/alerts/:alert_id/ack` | `{"type": "alert_acknowledged", "device_id": "<uuid>", "alert": <alert>}` |
| `device_updated` | `PATCH /api/v1/devices/:id/sharing` | `{"type": "device_updated", "device": <device>}` |
| `community_pet_updated` | Another owner's pet is on the community map and moved, or its tracking mode or sharing changed (`/api/v1/ws` only) | `{"type": "community_pet_updated", "pet": <community pet>}` |
| `community_pet_removed` | Another owner's pet left the community map: made private, `lost_only` and no longer lost, or deleted (`/api/v1/ws` only) | `{"type": "community_pet_removed", "pet_id": "<uuid>"}` |

`<device>`, `<safe zone>`, `<device config>`, `<alert>`, and
`<community pet>` have the same shape as the REST responses. Only the owner
receives the events about their devices. Other owners receive only the two
`community_pet_*` events, and only while the pet is visible to them (or
leaving the map); an owner never receives community events about their own
pets. `device_created` never carries the device token, and
token rotation is not broadcast at all.

A `telemetry` event has the same `telemetry`, `geofence_status`, and
`alerts_triggered` fields as the `POST /api/v1/telemetry` response, plus
`type`; it does not include the collar's `config` (use `config_updated` for
that). Battery alerts (`low_battery`, `critical_battery`) arrive inside
`alerts_triggered`. A batch upload publishes one `telemetry` event per accepted
point, oldest first, each with that point's own geofence status and alerts;
duplicates publish nothing.

Acknowledging an already acknowledged alert publishes `alert_acknowledged`
again with the unchanged `acknowledged_at`. Deleting a device does not emit
`safe_zone_deleted` for its zones; clients should drop them along with the
device.

Sending the text frame `ping` returns `{"type": "pong"}`, an application-level
heartbeat for clients (like browsers) that cannot send protocol pings.
Protocol-level ping frames are answered as usual. Other client frames are
ignored.

Handshake errors are returned as JSON before the upgrade:

| Status | When |
| --- | --- |
| `400` | `:id` is not a valid UUID |
| `401` | No valid owner session (`WWW-Authenticate: Bearer`) |
| `404` | The device does not exist or belongs to another owner |
| `405` | The method is not `GET` (`allow: GET`) |
| `403` | The request has an `Origin` header that does not match its `Host` |
| `426` | A plain HTTP request without `Upgrade: websocket` |

The `Origin` check blocks cross-site WebSocket hijacking, because browsers do
not apply CORS to WebSockets. Clients that send no `Origin` header, such as
scripts and CLI tools, are allowed. A device-scoped socket stays open after its
device is deleted; it just receives no further events.

**How it works:** `pubsub.gleam` is an OTP actor registered under a name and
started by the application supervisor before the HTTP server. Every event
carries the id of the owner whose device it is about. Each WebSocket process
subscribes itself with a filter: `OwnerFeed(owner_id, include_community)`
(the owner's devices, plus other owners' community events) or
`OwnerDeviceOnly(owner_id, device_id)`. The owner id is never part of the
JSON frames. The actor
monitors every subscriber. A connection's `on_close` unsubscribes it, and the
monitor removes subscribers whose process exits for any other reason (even
`kill`), so dead subscribers never accumulate. Each WebSocket also monitors the
PubSub actor. If the actor crashes, the supervisor restarts it with an empty
subscriber list, and open sockets close so clients reconnect and subscribe
again. HTTP handlers keep working while the actor restarts; events published
in that window are dropped with a warning.

## API reference

All API responses are JSON (only `/` and `/static/*` serve other content).
Errors always use the shape `{"error": "message"}`.
Timestamps are RFC 3339 strings and are returned in UTC.

| Method | Path | Success | Errors |
| --- | --- | --- | --- |
| `GET` | `/` | 200 (live map HTML) | |
| `GET` | `/static/*` | 200 | 404 |
| `GET` | `/health` | 200 | 503 if the database is unreachable |
| `POST` | `/api/v1/auth/register` | 201 (`owner`, `session_token`, cookie) | 400, 409 (email taken), 415 |
| `POST` | `/api/v1/auth/login` | 200 (`owner`, `session_token`, cookie) | 400, 401 (wrong email or password), 415 |
| `POST` | `/api/v1/auth/logout` | 204 (clears the cookie) | 401, 403 (cross-origin cookie request) |
| `GET` | `/api/v1/auth/me` | 200 (`owner`, `demo_mode`) | 401 |
| `GET` | `/api/v1/auth/demo-accounts` | 200 (`demo_mode`, `accounts`), only with `DEMO_MODE=true` | 404 (demo mode off) |
| `GET` | `/api/v1/community/pets` | 200 | 400 (invalid filter), 401 |
| `POST` | `/api/v1/devices` | 201 (includes `device_token`) | 400, 409 (duplicate `hardware_id`), 415 |
| `GET` | `/api/v1/devices` | 200 | |
| `GET` | `/api/v1/devices/:id` | 200 | 400 (malformed UUID), 404 |
| `DELETE` | `/api/v1/devices/:id` | 204 | 400, 404 |
| `POST` | `/api/v1/devices/:id/rotate-token` | 200 | 400, 404 |
| `GET` | `/api/v1/devices/:id/config` | 200 | 400, 404 |
| `PATCH` | `/api/v1/devices/:id/config` | 200 | 400 (invalid field or rule), 404, 415 |
| `PATCH` | `/api/v1/devices/:id/sharing` | 200 (the device) | 400, 404, 415 |
| `POST` | `/api/v1/devices/:id/safe-zones` | 201 | 400, 404 |
| `GET` | `/api/v1/devices/:id/safe-zones` | 200 | 400, 404 |
| `PATCH` | `/api/v1/devices/:id/safe-zones/:zone_id` | 200 | 400, 404, 415 |
| `DELETE` | `/api/v1/devices/:id/safe-zones/:zone_id` | 204 | 400, 404 |
| `POST` | `/api/v1/telemetry` | 201 | 400, 401 (missing token), 403 (wrong token), 404 (unknown device), 409 (duplicate `recorded_at`) |
| `POST` | `/api/v1/telemetry/batch` | 201 | 400 (any malformed point), 401, 403, 404, 409 (every point a duplicate) |
| `GET` | `/api/v1/devices/:id/latest` | 200 | 400, 404 (unknown device or no telemetry) |
| `GET` | `/api/v1/devices/:id/history` | 200 | 400, 404 |
| `GET` | `/api/v1/devices/:id/alerts` | 200 | 400, 404 |
| `POST` | `/api/v1/devices/:id/alerts/:alert_id/ack` | 200 | 400, 404 |
| `GET` | `/api/v1/ws` | 101 (WebSocket) | 401, 403, 405, 426 |
| `GET` | `/api/v1/devices/:id/ws` | 101 (WebSocket) | 400, 401, 403, 404, 405, 426 |
| `GET` | `/api/v1/push/vapid-public-key` | 200 (`public_key`) | 401, 503 (Web Push disabled) |
| `GET` | `/api/v1/push/subscriptions` | 200 (`subscriptions`) | 401 |
| `POST` | `/api/v1/push/subscriptions` | 201 (created, or updated for the same endpoint) | 400, 401, 403, 415, 503 (Web Push disabled) |
| `DELETE` | `/api/v1/push/subscriptions/:id` | 204 | 400, 401, 403, 404 |
| `GET` | `/api/v1/webhooks` | 200 (`webhooks`, never the secret) | 401 |
| `POST` | `/api/v1/webhooks` | 201 (includes `secret`, once) | 400, 401, 403, 415 |
| `PATCH` | `/api/v1/webhooks/:id` | 200 (`name`, `url`, `active` edited; no secret) | 400, 401, 403, 404, 415 |
| `POST` | `/api/v1/webhooks/:id/rotate-secret` | 200 (includes the new `secret`, once) | 400, 401, 403, 404 |
| `DELETE` | `/api/v1/webhooks/:id` | 204 | 400, 401, 403, 404 |
| `GET` | `/api/v1/deliveries` | 200 (`deliveries`, newest first) | 400 (invalid filter), 401 |

A known path called with the wrong method returns `405` with an `allow` header
(for example `allow: GET, PATCH` on `/config`). Unknown paths return `404`.
Request bodies must be sent with `Content-Type: application/json`.

Authentication:

- `/`, `/static/*`, `/health`, `register`, `login`, and `demo-accounts` are
  public.
- The two telemetry endpoints require the collar's device token (see
  [Collar authentication](#collar-authentication)).
- Every other endpoint (`/api/v1/devices*`, `/api/v1/community/pets`,
  `/api/v1/push/*`, `/api/v1/webhooks*`, `/api/v1/deliveries`, `logout`,
  `me`, and both WebSockets) requires an owner session. Without one
  it returns `401 {"error": "Authentication required"}` with
  `WWW-Authenticate: Bearer`. These endpoints never accept a `ptk_` collar
  token.
- Every `/api/v1/devices/:id...` endpoint answers a device of another owner
  exactly like a device that does not exist (`404 {"error": "Device not
  found"}`), so device ids cannot be probed. `GET /api/v1/devices` lists only
  the caller's devices. Webhooks and push subscriptions of another owner
  answer `404` the same way, and `GET /api/v1/deliveries` lists only the
  caller's deliveries.

### Owner accounts

```sh
curl -X POST http://localhost:8080/api/v1/auth/register \
  -H 'Content-Type: application/json' \
  -d '{"email": "me@example.com", "password": "correct horse", "display_name": "Ana"}'
# 201 {"owner": {"id": "...", "email": "me@example.com", "display_name": "Ana",
#      "created_at": "..."}, "session_token": "pts_3f9a..."}

curl -X POST http://localhost:8080/api/v1/auth/login \
  -H 'Content-Type: application/json' \
  -d '{"email": "me@example.com", "password": "correct horse"}'
# 200, same shape as register

curl -H "Authorization: Bearer $SESSION_TOKEN" http://localhost:8080/api/v1/auth/me
# 200 {"owner": {...}, "demo_mode": false}

curl -X POST -H "Authorization: Bearer $SESSION_TOKEN" http://localhost:8080/api/v1/auth/logout
# 204
```

- `email` is trimmed and lowercased, must look like `local@domain.tld`, and is
  at most 254 bytes. It is unique: registering it again (in any case) returns
  `409 {"error": "An account with this email already exists"}`.
- `password` must be 8 to 128 bytes (UTF-8). It is stored as PBKDF2-HMAC-SHA256
  with 600 000 iterations and a 16-byte random salt, in the PHC string format
  `$pbkdf2-sha256$i=600000$<salt>$<hash>`, using OTP's `crypto` module (no
  extra native code).
- `display_name` is trimmed and must be 1 to 60 characters. Other owners see it
  on the community map.
- Login answers a wrong password, an unknown email, and a password of invalid
  length with the same `401 {"error": "Invalid email or password"}`. An
  unknown email still costs one full PBKDF2 derivation, so timing does not
  reveal which emails have accounts.

Register and login return a new session, both in the body (`session_token`, for
API clients and scripts) and as a cookie (for browsers):

```text
Set-Cookie: pt_session=pts_...; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800[; Secure]
```

`Secure` is added when `COOKIE_SECURE` is true. Auth responses carry
`Cache-Control: no-store`. Session tokens are `pts_` followed by 64 lowercase
hex characters (32 random bytes). Only their SHA-256 is stored, and a session
expires 7 days after it was created; logging in prunes the owner's expired
sessions. Logout ends only the session it was called with and clears the
cookie (`Max-Age=0`).

#### Demo accounts (`DEMO_MODE=true` only)

```sh
curl http://localhost:8080/api/v1/auth/demo-accounts
# 200 {"demo_mode": true, "accounts": [
#   {"email": "camila@demo.local", "display_name": "Camila", "pet_count": 2}, ...]}
```

Lists the owners whose email ends in `@demo.local` (seeded by
`scripts/simulate_community.py`), ordered by display name, with how many
devices each owns. It never returns passwords: the web map signs in to a demo
account with a normal `POST /api/v1/auth/login` and the documented local demo
password. Without `DEMO_MODE=true` (the default, and always in production) it
answers `404 {"error": "Not found"}` without touching the database. Other
methods get `405` with `allow: GET`.

Requests present the session as `Authorization: Bearer pts_...` (checked
first) or as the `pt_session` cookie. A cookie-authenticated request with a
method other than `GET` or `HEAD` and an `Origin` header that does not match
its `Host` is refused with `403 {"error": "Cross-origin request rejected"}`
(cross-site request forgery protection on top of `SameSite=Lax`). Bearer
requests and requests without `Origin` (scripts, CLI tools) are not affected.

### Devices

```sh
curl -X POST http://localhost:8080/api/v1/devices \
  -H 'Content-Type: application/json' \
  -d '{"name": "Luna", "hardware_id": "collar-001"}'

curl http://localhost:8080/api/v1/devices          # {"devices": [...]}, newest first
curl http://localhost:8080/api/v1/devices/$DEVICE_ID
curl -X DELETE http://localhost:8080/api/v1/devices/$DEVICE_ID
```

(Every dashboard example in this README omits the session for brevity: add
`-H "Authorization: Bearer $SESSION_TOKEN"`.)

A device:

```json
{
  "id": "6af7...", "name": "Luna", "hardware_id": "collar-001",
  "created_at": "2026-12-11T21:58:00.123456Z",
  "has_token": true,
  "battery_tier": "normal",
  "config": {"device_id": "6af7...", "config_version": 1, "tracking_mode": "normal", "...": "..."},
  "map_visibility": "community",
  "approximate_location": true
}
```

A new device belongs to the owner who registered it.

`POST /api/v1/devices` returns `201` with the device plus a top-level
`device_token`. This is the only time the token is returned: store it on the
collar. Lost tokens cannot be recovered, only rotated:

```sh
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/rotate-token
# 200 {"device_id":"6af7...","device_token":"ptk_9c1f..."}
```

Rotation replaces the stored hash, so the old token stops working
immediately. Both responses carry `Cache-Control: no-store`.

- `name` and `hardware_id` are trimmed and must not be empty.
- `has_token` is `false` only for devices registered before migration `003`
  until their token is first rotated.
- `battery_tier` is `normal`, `low`, or `critical` (see
  [Battery alerts](#battery-alerts)).
- `config` is the device configuration (see
  [Device configuration](#device-configuration)).
- `map_visibility` and `approximate_location` are the community map sharing
  settings (see [Sharing and the community map](#sharing-and-the-community-map)).
  `POST` accepts both as optional fields (defaults `"community"` and `true`).
- Deleting a device also deletes its telemetry, safe zones, zone state, and
  alerts.

### Safe zones

```sh
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones \
  -H 'Content-Type: application/json' \
  -d '{"name": "Home Yard", "center_lat": -34.6037, "center_lng": -58.3816, "radius_m": 150}'
# 201 {"id":"...","device_id":"...","name":"Home Yard","shape":"circle",
#      "center_lat":-34.6037,"center_lng":-58.3816,"radius_m":150.0,
#      "active":true,"created_at":"..."}

# A polygon: a closed ring of {lat, lng} vertices (the last one repeats the first).
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones \
  -H 'Content-Type: application/json' \
  -d '{"name": "Park", "shape": "polygon", "vertices": [
        {"lat": -34.610, "lng": -58.390}, {"lat": -34.610, "lng": -58.386},
        {"lat": -34.6085, "lng": -58.386}, {"lat": -34.6085, "lng": -58.3885},
        {"lat": -34.606, "lng": -58.3885}, {"lat": -34.606, "lng": -58.390},
        {"lat": -34.610, "lng": -58.390}]}'
# 201 {"id":"...","device_id":"...","name":"Park","shape":"polygon",
#      "vertices":[{"lat":-34.61,"lng":-58.39}, ..., {"lat":-34.61,"lng":-58.39}],
#      "active":true,"created_at":"..."}

curl http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones   # {"safe_zones": [...]}

curl -X PATCH http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones/$ZONE_ID \
  -H 'Content-Type: application/json' \
  -d '{"name": "Home Yard + Garden", "radius_m": 200}'
# 200 <safe zone>

curl -X DELETE http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones/$ZONE_ID
```

A zone is a `circle` (the default when `shape` is omitted, so existing clients
keep working unchanged) or a `polygon`. Responses always include `shape`, plus
`center_lat`, `center_lng`, and `radius_m` for a circle or `vertices` for a
polygon, never both. Sending the other shape's fields returns `400`
(`vertices` without `shape: "polygon"`, or `center_lat`, `center_lng`,
`radius_m` with it), as does any other `shape`.

Validation rules:

- `center_lat` must be in `[-90, 90]` and `center_lng` in `[-180, 180]`.
- `radius_m` must be in `(0, 100000]` metres.
- `vertices` must be an explicitly closed ring of 4 to 256 entries (3 to 255
  distinct vertices plus the first one repeated at the end), with every
  `lat` in `[-90, 90]` and `lng` in `[-180, 180]`. The ring may not repeat a
  vertex (consecutively or anywhere else), touch or cross itself (including
  T-junctions and edges doubling back over each other), or enclose (nearly)
  zero area. It may cross the antimeridian (an edge whose longitudes differ by
  more than 180 degrees goes the short way across it), but it must span less
  than 180 degrees of longitude. PostGIS then checks the ring again
  (`ST_IsValid`) and its area on the sphere, which must be greater than 0 and
  less than half of the Earth's surface. A failed check is a `400` with the
  reason, never a `500`.
- Either orientation is accepted. Polygons are stored and returned
  counter-clockwise (`ST_ForcePolygonCCW`), starting at the same vertex, with
  longitudes in `[-180, 180]`.
- Numbers may be sent as JSON integers or floats.

`PATCH` accepts any non-empty subset of `name`, `active`, and the current
shape's geometry fields: `center_lat`, `center_lng`, and `radius_m` for a
circle, `vertices` (a whole new ring) for a polygon, validated with the same
rules. The other shape's fields return `400`. `shape` is read-only: echoing
the current shape is allowed, changing it returns `400` (delete the zone and
create a new one instead). Unknown fields, wrong types, and `null` values
return `400`; the read-only `id`, `device_id`, and `created_at` are ignored.
The PostGIS `center` (circles) or `boundary` (polygons) is recomputed from
the merged fields. When the geometry or the `active` flag changes, the zone's
stored inside/outside state is cleared in the same transaction, so the next
point for that zone sets a new baseline without an alert (a zone that moved
or was re-enabled does not report a crossing the pet never made). A missing
device or a zone of another device returns `404`.

Polygons are stored as `GEOGRAPHY(POLYGON, 4326)` in `safe_zones.boundary`
(GIST-indexed), so their edges are great-circle arcs; over the distances of a
safe zone they match the straight lines drawn on the map to well under a
metre.

Deleting a zone keeps its past alerts, with `safe_zone_id` set to `null`.

### Telemetry ingestion

```sh
curl -X POST http://localhost:8080/api/v1/telemetry \
  -H 'Content-Type: application/json' \
  -H "Authorization: Bearer $DEVICE_TOKEN" \
  -d '{
        "device_id": "'$DEVICE_ID'",
        "recorded_at": "2026-12-11T22:00:25Z",
        "latitude": -34.6007,
        "longitude": -58.3806,
        "altitude_m": 25.0,
        "accuracy_m": 4.5,
        "speed_mps": 1.2,
        "battery_pct": 92,
        "signal_rssi": -73
      }'
```

```json
{
  "telemetry": {
    "device_id": "...", "recorded_at": "2026-12-11T22:00:25Z",
    "received_at": "2026-12-11T22:00:26.101Z", "latitude": -34.6007,
    "longitude": -58.3806, "altitude_m": 25.0, "accuracy_m": 4.5,
    "speed_mps": 1.2, "battery_pct": 92, "signal_rssi": -73
  },
  "geofence_status": [
    {"safe_zone_id": "...", "name": "Home Yard", "inside": false, "distance_m": 345.21}
  ],
  "alerts_triggered": [
    {"id": "...", "device_id": "...", "safe_zone_id": "...", "alert_type": "exited_safe_zone",
     "message": "Luna left safe zone 'Home Yard' (345.2 m from center)",
     "latitude": -34.6007, "longitude": -58.3806,
     "recorded_at": "2026-12-11T22:00:25Z", "created_at": "...", "acknowledged_at": null}
  ],
  "config": {"device_id": "...", "config_version": 2, "tracking_mode": "live", "...": "..."}
}
```

For a circle, `distance_m` is the distance to its center and the alert message
says `(345.2 m from center)`. For a polygon, `distance_m` is `0` inside and the
distance to the nearest edge outside, and the messages say
`Luna left safe zone 'Park' (137.0 m outside the boundary)` and
`Luna entered safe zone 'Park' (inside the boundary)`.

`config` is the device's current configuration, piggybacked so the collar
picks up changes on its next upload. A duplicate `(device_id, recorded_at)`
returns:

```json
{"error": "Telemetry for this device and recorded_at has already been received", "config": {...}}
```

Required fields:

- `device_id`: a UUID.
- `latitude`: in `[-90, 90]`.
- `longitude`: in `[-180, 180]`.

Optional fields (may be omitted or `null`):

- `recorded_at`: RFC 3339 with a timezone. Defaults to the database clock. It may be at most 5 minutes in the future.
- `altitude_m`
- `accuracy_m` (`>= 0`)
- `speed_mps` (`>= 0`)
- `battery_pct`: an integer in `0..100`.
- `signal_rssi`: an integer that fits in a SMALLINT.

Ingestion runs in a single transaction:

1. Lock the device row (`SELECT ... FOR NO KEY UPDATE`). This serialises
   concurrent pings from the same collar, and configuration and safe zone
   edits.
2. Check the device token (see [Collar authentication](#collar-authentication)).
3. Insert the point with `ON CONFLICT DO NOTHING`. A duplicate
   `(device_id, recorded_at)` returns `409`, and neither geofences nor the
   battery are evaluated again.
4. Measure the stored point against every active safe zone on `geography`
   (metres, WGS 84): `ST_DWithin` / `ST_Distance` to the center of a circle,
   `ST_Covers` / `ST_Distance` to the boundary of a polygon (a point on the
   boundary is inside; `distance_m` is `0` inside a polygon).
5. Compare the result with each zone's last known state in `safe_zone_states`:

   | Prior state | Observation | Effect |
   | --- | --- | --- |
   | none | any | Store the state, no alert |
   | inside | outside, newer | Update the state, `exited_safe_zone` alert |
   | outside | inside, newer | Update the state, `entered_safe_zone` alert |
   | same as observation | newer | Update the timestamp, no alert |
   | any | older than the stored state (late delivery) | Leave the state alone, no alert |

6. Update the battery tier from `battery_pct` and raise a battery alert if it
   got worse (see [Battery alerts](#battery-alerts)).

#### Batch upload

A collar that was offline flushes its queue with one request of 1 to 100
points. Each point has the same fields as a single upload, without
`device_id`. This is exactly the body the firmware's
`sim7080g::encode_telemetry_batch_json` produces (at most 960 B, so at most 11
points per firmware request); `protocol/vectors/telemetry_batch.json` holds
firmware-encoded batches that this backend's tests decode byte for byte, and a
bare JSON array is rejected:

```sh
curl -X POST http://localhost:8080/api/v1/telemetry/batch \
  -H 'Content-Type: application/json' \
  -H "Authorization: Bearer $DEVICE_TOKEN" \
  -d '{"device_id": "'$DEVICE_ID'", "points": [
        {"recorded_at": "2026-12-11T22:00:25Z", "latitude": -34.6007, "longitude": -58.3806, "battery_pct": 41},
        {"recorded_at": "2026-12-11T22:05:25Z", "latitude": -34.6009, "longitude": -58.3810, "battery_pct": 40}
      ]}'
```

```json
{
  "accepted": 2,
  "duplicates": 0,
  "telemetry": [{...}, {...}],
  "geofence_status": [...],
  "alerts_triggered": [...],
  "config": {...}
}
```

- The whole request is validated first. Any malformed point returns `400`
  naming its zero-based index (`points[3]: latitude must be between -90.0 and
  90.0`), and nothing is stored.
- Points are sorted by `recorded_at` (oldest first) and ingested in one
  transaction, exactly like single uploads, so zone and battery state advance
  in time order. Points without `recorded_at` get the API server's clock,
  1 µs apart in request order.
- Points already received are skipped and counted in `duplicates`.
- `telemetry` lists the stored points, oldest first. `geofence_status` is the
  newest stored point's status. `alerts_triggered` holds every alert the batch
  raised, oldest first.
- If every point is a duplicate, the response is `409`:
  `{"error": "All telemetry points in batch have already been received",
  "accepted": 0, "duplicates": N, "config": {...}}`.

#### Collar authentication

Both telemetry endpoints read the device token from
`Authorization: Bearer <token>` (the scheme is case-insensitive and the token
is trimmed) or, if there is no bearer token, from `X-Device-Token: <token>`.

| Device | Token | Response |
| --- | --- | --- |
| does not exist | any | `404 {"error": "Device not found"}` |
| has a token | missing | `401 {"error": "Missing device token"}` with `WWW-Authenticate: Bearer` |
| has a token | wrong | `403 {"error": "Invalid device token"}` |
| has a token | correct | accepted |
| registered before migration `003` (`has_token: false`) | ignored | accepted |

Tokens are `ptk_` followed by 64 lowercase hex characters (32 random bytes from
`crypto.strong_random_bytes`). Only their SHA-256 is stored
(`devices.token_hash`), and comparison uses `crypto.secure_compare` on the
digests. The status codes match tracker-core's `UploadOutcome` (table in
[../protocol/README.md](../protocol/README.md), section 5, checked by
`protocol/vectors/status_outcomes.json`): `401`/`403`/
`404` mean "stop retrying, the collar needs re-provisioning", `409` means "the
point is already stored, drop it from the queue", and `400` means "malformed,
drop it".

#### Battery alerts

`battery_pct` drives a per-device battery tier with the same thresholds and
hysteresis as tracker-core's `battery.rs` (both checked against
`protocol/vectors/battery_tiers.json`):

| Tier | Entered at | Left at |
| --- | --- | --- |
| `low` | `battery_pct <= 20` | `>= 25` (back to `normal`) |
| `critical` | `battery_pct <= 10` | `>= 15` (to `low` or `normal`) |

- Only a worsening transition raises an alert: `normal` → `low` raises
  `low_battery` ("Luna battery is low (19%)"), and `normal` or `low` →
  `critical` raises `critical_battery` ("Luna battery is critical (9%)").
  Battery alerts have `safe_zone_id: null`.
- Recovering, or staying in the same tier, only updates the tier. So a reading
  that wobbles around a threshold (19 % → 22 % → 19 %) raises one alert.
- Points without `battery_pct`, and points older than the newest point that
  set the tier (late delivery), leave the tier alone.
- The payload has no charging flag, so the firmware's "charging clears the
  tier" rule does not apply server-side; the tier recovers once the reported
  level crosses the exit threshold.

### Device configuration

Every collar has a remote configuration, the same `DeviceConfig` as
tracker-core's `config.rs` (bounds, defaults, and rules are specified in
[../protocol/README.md](../protocol/README.md), section 6, and checked on both
sides against `protocol/vectors/device_config.json`):

```sh
curl http://localhost:8080/api/v1/devices/$DEVICE_ID/config

curl -X PATCH http://localhost:8080/api/v1/devices/$DEVICE_ID/config \
  -H 'Content-Type: application/json' \
  -d '{"tracking_mode": "live", "live_interval_s": 20}'
```

```json
{
  "device_id": "...",
  "config_version": 2,
  "tracking_mode": "live",
  "normal_interval_s": 300,
  "live_interval_s": 20,
  "eco_interval_s": 900,
  "stationary_max_interval_s": 1800,
  "stationary_radius_m": 25,
  "gnss_timeout_warm_s": 45,
  "gnss_timeout_cold_s": 90,
  "max_batches_per_wake": 8
}
```

| Field | Default | Allowed |
| --- | --- | --- |
| `tracking_mode` | `normal` | `normal`, `live`, `eco` |
| `normal_interval_s` | `300` | `60..3600` |
| `live_interval_s` | `30` | `15..300` |
| `eco_interval_s` | `900` | `300..7200` |
| `stationary_max_interval_s` | `1800` | `60..7200` |
| `stationary_radius_m` | `25` | `5..500` |
| `gnss_timeout_warm_s` | `45` | `10..300` |
| `gnss_timeout_cold_s` | `90` | `10..300` |
| `max_batches_per_wake` | `8` | `1..32` |

Cross-field rules (also enforced by `CHECK` constraints):

- `live_interval_s <= normal_interval_s <= eco_interval_s`
- `normal_interval_s <= stationary_max_interval_s`
- `gnss_timeout_warm_s <= gnss_timeout_cold_s`

`PATCH` accepts any non-empty subset of the nine fields above. In one
transaction it locks the device row, merges the patch into the current
configuration, validates the result, and increments `config_version`. The
merged configuration must pass every rule, so a patch may need to move several
fields together (for example `{"live_interval_s": 300, "normal_interval_s":
600}`). Errors return `400` with a message such as
`live_interval_s must be less than or equal to normal_interval_s (120 > 90)`:
unknown fields, wrong types, `null`, out-of-range values, an unknown
`tracking_mode`, and an empty patch. `device_id` and `config_version` are
read-only and ignored. A successful patch publishes `config_updated`, and the
collar receives the new configuration in its next upload response.

### Latest position, history, and alerts

```sh
curl http://localhost:8080/api/v1/devices/$DEVICE_ID/latest
# {"telemetry": {...}}

curl "http://localhost:8080/api/v1/devices/$DEVICE_ID/history?from=2026-12-11T00:00:00Z&to=2026-12-12T00:00:00Z&limit=1000"
# {"device_id":"...","count":8,"points":[...]}     (oldest first)

curl "http://localhost:8080/api/v1/devices/$DEVICE_ID/alerts?limit=20"
# {"device_id":"...","alerts":[...]}               (newest first)
```

History parameters:

- `from` and `to` are optional, inclusive RFC 3339 bounds. `from` must not be later than `to`.
- `limit` must be in `1..5000` (default `500`).
- Without `from`, history returns the *oldest* matching points first. Pass `from` to page forward.

For alerts, `limit` must be in `1..500` (default `50`). Alert types are
`exited_safe_zone`, `entered_safe_zone`, `low_battery`, and
`critical_battery`. Every alert has `acknowledged_at` (`null` until
acknowledged):

```sh
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/alerts/$ALERT_ID/ack
# 200 <alert> with "acknowledged_at": "2026-12-11T22:10:00.123456Z"
```

Acknowledging is idempotent: a second call keeps the first `acknowledged_at`.
An alert that does not exist or belongs to another device returns `404`.

In query strings, either use the `Z` suffix or percent-encode `+` as `%2B` in
UTC offsets. An unencoded `+` is decoded as a space.

### Sharing and the community map

Each device has two sharing settings, changed with a partial update:

```sh
curl -X PATCH http://localhost:8080/api/v1/devices/$DEVICE_ID/sharing \
  -H 'Content-Type: application/json' \
  -d '{"map_visibility": "lost_only", "approximate_location": true}'
# 200 <device>
```

| `map_visibility` | Other owners see the pet |
| --- | --- |
| `community` (default) | Always |
| `private` | Never |
| `lost_only` | Only while it is lost (`tracking_mode: "live"`) |

The body accepts any non-empty subset of the two fields. Unknown fields, wrong
types, `null`, and an unknown `map_visibility` return `400`. A successful
patch publishes `device_updated` to the owner and `community_pet_updated` or
`community_pet_removed` to other owners.

`GET /api/v1/community/pets` lists the pets of other owners that are visible
to the caller and have a known position, newest fix first. The caller's own
pets are never listed:

```json
{"pets": [
  {"pet_id": "6af7...", "name": "Luna", "owner_display_name": "Ana",
   "status": "community", "is_lost": false,
   "latitude": -34.603512, "longitude": -58.381977,
   "is_approximate": true, "approximate_radius_m": 150,
   "recorded_at": "2026-12-11T22:00:25Z"}
]}
```

These ten fields are all a community pet has: no hardware id, battery, token,
safe zones, configuration, owner id, or email. `pet_id` is the device id.

- **Lost** (`tracking_mode: "live"`): `status: "lost"`, `is_lost: true`, the
  exact last position, `is_approximate: false`, `approximate_radius_m: null`.
  A lost pet is always shown exactly, whatever `approximate_location` says,
  so people nearby can help find it.
- **Not lost** with `approximate_location: true` (the default):
  `status: "community"` and a position within about 150 m of the real one
  (`is_approximate: true`, `approximate_radius_m: 150`).
- **Not lost** with `approximate_location: false`: the exact position,
  `is_approximate: false`.

The approximate position is deterministic. The real position is snapped to a
grid of 150 m cells, and the reported point is the center of its cell plus an
offset of at most 40 m derived from
`HMAC-SHA256(SECRET_KEY_BASE, device id, 15-minute time bucket, cell)`. So it
stays the same while the pet stays in a cell and does not change on every
request (averaging many responses reveals nothing more than the cell). It
moves when the pet changes cell or every 15 minutes, and it is never more
than about 146 m from the real position.

Query parameters (all optional):

- `lost_only=true|false`: only lost pets.
- `limit`: `1..500` (default `200`).
- A bounding box, `min_lat`, `max_lat`, `min_lng`, `max_lng` (all four, with
  `min <= max`; split a box that crosses the antimeridian into two requests),
  **or** a circle, `lat`, `lng`, `radius_m` (`0 < radius_m <= 100000`), not
  both.

Spatial filters are applied to the reported positions, never to the real
ones, so narrowing a filter cannot reveal more than the map already shows.
The database first selects candidates around the real positions with a margin
larger than any offset, then the API keeps those whose reported position is
inside the area. `limit` applies to the candidates, so a filtered response
can hold fewer than `limit` pets even when more match.

The pet's last position (`devices.last_lat`, `last_lng`, `last_location`,
`last_recorded_at`) is updated inside the ingestion transaction whenever a
stored point is newer than it. Then the API publishes `community_pet_updated`
to other owners.

### Alert delivery: Web Push and webhooks

Every alert (`exited_safe_zone`, `entered_safe_zone`, `low_battery`,
`critical_battery`) is delivered to each of the owner's push subscriptions
and active webhooks:

- **Transactional outbox.** The ingestion transaction that stores an alert
  also inserts one `pending` row per target into `alert_deliveries`, so an
  alert is never stored without its deliveries (and never delivered if the
  upload rolls back). After the commit, the telemetry handler wakes the
  delivery worker.
- **Delivery worker.** A supervised OTP actor runs a batch when woken and
  every `DELIVERY_POLL_MS`, which also picks up retries and deliveries left
  pending by a restart. A batch leases up to 16 due deliveries in one
  statement (`FOR UPDATE SKIP LOCKED`, moving `next_attempt_at` 60 s ahead so
  no other worker or API instance claims them meanwhile) and sends them
  concurrently with OTP's `httpc` (10 s timeout, redirects never followed,
  HTTPS peers verified against the system CA store).
- **At least once, keyed by the alert id.** Every attempt of every channel
  carries `X-PetTracker-Delivery-Id: <alert id>` (also `Idempotency-Key` for
  webhooks, and the Web Push `Topic`). A response can be lost after the
  receiver processed it, so receivers must use the alert id to process each
  alert once.

| Outcome of an attempt | Result |
| --- | --- |
| `2xx` | `delivered` |
| `408`, `425`, `429`, `5xx`, or no response (connection error, timeout) | Retry after `DELIVERY_RETRY_BASE_MS × 2^(attempts − 1)` (at most 5 minutes), or after `Retry-After` seconds if that is longer. `dead_letter` once `DELIVERY_MAX_ATTEMPTS` attempts failed |
| Web Push `404` or `410` | `dead_letter`, and the push subscription is deleted (the browser unsubscribed or it expired) |
| `3xx` (redirects are not followed) or any other `4xx` | `dead_letter` |
| The webhook was deleted or deactivated, or the subscription deleted, before the attempt | `dead_letter` without an attempt |
| The URL is no longer allowed (`http://` with `ALLOW_INSECURE_DELIVERY_URLS=false`), or Web Push is disabled | `dead_letter` without an attempt |

`max_attempts` is fixed per delivery from `DELIVERY_MAX_ATTEMPTS` when the
alert is stored.

#### Webhooks

```sh
curl -X POST http://localhost:8080/api/v1/webhooks -H "Authorization: Bearer $SESSION" \
  -H 'Content-Type: application/json' \
  -d '{"name": "Home automation", "url": "https://hooks.example.com/pet-alerts"}'
# 201 {"id":"...","name":"Home automation","url":"https://hooks.example.com/pet-alerts",
#      "active":true,"created_at":"...","secret":"whsec_3b1f...(64 hex digits)"}
```

- `url` must be an absolute `https://` URL (or `http://` while
  `ALLOW_INSECURE_DELIVERY_URLS` is on) of at most 2048 characters, with a
  host and no credentials, fragment, whitespace, or control characters.
  `name` is 1 to 100 characters; `active` defaults to `true`.
- The secret (`whsec_` + 64 hex digits) is returned only by `POST` and by
  `POST /api/v1/webhooks/:id/rotate-secret` (with `Cache-Control: no-store`),
  never by `GET` or `PATCH`. Rotating takes effect for every later attempt.
- `PATCH /api/v1/webhooks/:id` accepts `name`, `url`, and `active`. An
  inactive webhook gets no new deliveries; its pending ones are dead
  lettered.

Each delivery is a `POST` with `Content-Type: application/json`:

```text
X-PetTracker-Event: alert
X-PetTracker-Delivery-Id: 5f0c...   (the alert id; also Idempotency-Key)
X-PetTracker-Timestamp: 1765000000  (Unix seconds of this attempt)
X-PetTracker-Signature: sha256=<hex HMAC-SHA256(secret, timestamp + "." + raw body)>

{"event":"alert","delivery_id":"5f0c...","alert":{"id":"5f0c...","device_id":"...",
 "safe_zone_id":null,"alert_type":"low_battery","message":"Luna battery is low (15%)",
 "latitude":-34.6037,"longitude":-58.3816,"recorded_at":"...","created_at":"...",
 "acknowledged_at":null}}
```

The HMAC key is the whole secret string, `whsec_` prefix included. A
receiver should recompute the signature over the raw body bytes, compare it
in constant time, reject stale timestamps, and skip delivery ids it has
already processed:

```python
import hashlib, hmac, time

def is_authentic(secret: str, timestamp: str, signature: str, body: bytes) -> bool:
    if abs(time.time() - int(timestamp)) > 300:
        return False
    mac = hmac.new(secret.encode(), timestamp.encode() + b"." + body, hashlib.sha256)
    return hmac.compare_digest("sha256=" + mac.hexdigest(), signature)
```

#### Web Push

The browser subscribes with the server's VAPID key and sends the result of
`PushSubscription.toJSON()`:

```sh
curl http://localhost:8080/api/v1/push/vapid-public-key -H "Authorization: Bearer $SESSION"
# 200 {"public_key":"BPs2jcoA1lA-..."}  -> PushManager.subscribe({applicationServerKey})

curl -X POST http://localhost:8080/api/v1/push/subscriptions -H "Authorization: Bearer $SESSION" \
  -H 'Content-Type: application/json' \
  -d '{"endpoint": "https://push.example.net/send/abc", "expirationTime": null,
       "keys": {"p256dh": "<base64url, 65 bytes>", "auth": "<base64url, 16 bytes>"},
       "user_agent": "Firefox on Android"}'
# 201 {"id":"...","endpoint":"https://push.example.net/send/abc",
#      "user_agent":"Firefox on Android","created_at":"..."}
```

- `endpoint` follows the webhook URL rules. `keys.p256dh` must decode to a
  point on P-256 and `keys.auth` to 16 bytes; both are stored as unpadded
  base64url and never returned. Subscribing the same endpoint again updates
  its keys. `user_agent` is an optional label (at most 512 characters).
- Without VAPID keys in production, `GET /api/v1/push/vapid-public-key` and
  `POST /api/v1/push/subscriptions` answer `503`.

Each message is the webhook JSON body above, encrypted for the subscription
(RFC 8291, `aes128gcm` content coding of RFC 8188) with a fresh P-256 key and
salt, as one record (`rs` 4096) of at most 3993 bytes of plaintext (long alert
messages are shortened). The request carries:

```text
Authorization: vapid t=<ES256 JWT>, k=<VAPID public key>   (RFC 8292)
Content-Encoding: aes128gcm
TTL: 86400
Urgency: high
Topic: <alert id without dashes>   (32 characters; retries replace each other at the push service)
X-PetTracker-Delivery-Id: <alert id>
```

The JWT is signed with the VAPID private key (ES256, raw `R || S`
signature), with `aud` set to the push endpoint's origin, `exp` 12 hours
ahead, and `sub` set to `VAPID_SUBJECT`.

#### Deliveries

```sh
curl "http://localhost:8080/api/v1/deliveries?alert_id=$ALERT_ID" -H "Authorization: Bearer $SESSION"
```

```json
{"deliveries": [{
  "id": "...", "alert_id": "5f0c...", "channel": "webhook", "target_id": "<webhook id>",
  "idempotency_key": "5f0c...", "status": "delivered", "attempts": 3, "max_attempts": 5,
  "next_attempt_at": null, "last_status_code": 200, "last_error": null,
  "created_at": "...", "delivered_at": "...", "dead_lettered_at": null
}]}
```

Optional filters: `alert_id` (UUID), `status` (`pending`, `delivered`,
`dead_letter`), and `limit` (`1..200`, default 50). `channel` is `webhook`
or `web_push`. `next_attempt_at` is set only while a delivery is `pending`;
`last_status_code` and `last_error` describe the latest attempt.

#### Delivery end-to-end check

`scripts/verify_deliveries.py` (standard library only) starts a fake
receiver on an ephemeral port, registers two owners with a webhook and a
push subscription each pointing at it, raises a low-battery alert for each,
and checks five scenarios:

1. Webhook retries: `500`, then `429` with `Retry-After: 0`, then `200`.
   Every attempt has a valid HMAC-SHA256 signature, a fresh timestamp, the
   same body, and the alert id; the receiver processes the alert exactly
   once; the delivery is `delivered` after 3 attempts, spaced by the backoff.
2. Web Push retries: `503`, then `201`. Every attempt has a VAPID header
   whose `k` is the API's public key and whose ES256 JWT verifies (with
   `aud`, `sub`, `exp` checked), `Content-Encoding: aes128gcm` with a valid
   86-byte header and a fresh salt and key, a `TTL`, a 32-character `Topic`,
   and the alert id; processed exactly once; `delivered` after 2 attempts.
3. A webhook that always answers `500`: `dead_letter` after 3 attempts,
   `last_status_code` 500.
4. A push endpoint answering `410 Gone`: `dead_letter` after 1 attempt, and
   the subscription is deleted.
5. Tenant isolation: each owner gets `404` on the other's webhook and
   subscription and sees none of its deliveries; then the webhook `PATCH`,
   `rotate-secret`, and `DELETE` endpoints.

Start the stack with short retry settings. The API container reaches the
receiver on the Docker host as `host.docker.internal` (mapped to the host
gateway in `docker-compose.yml`, so this also works on Linux):

```sh
DELIVERY_RETRY_BASE_MS=150 DELIVERY_POLL_MS=100 DELIVERY_MAX_ATTEMPTS=3 \
  docker compose up --build -d --wait
python3 scripts/verify_deliveries.py --base-url http://localhost:8080 \
  --receiver-host host.docker.internal
```

Use `--receiver-host 127.0.0.1` for an API running directly on the host.
`--max-attempts` and `--retry-base-ms` must match the API's settings, and
the receiver listens on all interfaces unless the receiver host is loopback
(`--bind` overrides it). Each run registers new owners, so it can be
repeated against the same database.

## Database migrations

The schema is managed by versioned SQL files in `priv/migrations/`, applied by
the API itself (`src/pet_tracker/db/migrations.gleam`) at every startup. The
files are bundled into the release, so no separate migration tool or init
script is needed:

1. The API starts the connection pool, then reads `priv/migrations/*.sql` in
   file name order.
2. In one transaction, it takes the advisory lock
   `pg_advisory_xact_lock(0x7065745F6D696772)` (the bytes spell `pet_migr`).
   It then creates the `schema_migrations` table if needed and applies every
   migration not yet recorded there, statement by statement. Each applied
   migration is recorded as `(version, checksum, applied_at)`, where `version`
   is the file name without `.sql` and `checksum` is the SHA-256 of the file.
3. Only after that transaction commits does the HTTP server start. Until then,
   `/health` does not answer and no request is served.

The log shows what happened:

```text
INFO Applied migration 001_initial_schema
INFO Applied migration 002_drop_redundant_telemetry_index
INFO Applied migration 003_device_config_auth_and_battery_alerts
INFO Applied migration 004_owners_sessions_and_community_map
INFO Applied migration 005_polygon_safe_zones
INFO Applied migration 006_alert_deliveries_push_and_webhooks
INFO Database schema is up to date: 6 migration(s) applied now, 0 already applied
```

Safety properties:

- **Concurrent startups** wait on the lock, so exactly one instance applies
  each migration. The lock is transaction-scoped, so PostgreSQL releases it on
  commit or rollback. It can never stay behind on a pooled connection the way
  a session-level `pg_advisory_lock` could.
- **All or nothing:** if any statement fails, the whole run rolls back.
  Nothing is recorded, and the API exits with status 1 after printing the
  migration, statement number, and PostgreSQL error to stderr. Compose then
  restarts it.
- **Applied migrations are immutable:** if an applied file's checksum no longer
  matches the recorded one, startup fails with `ChecksumMismatch`. Startup
  also fails when a pending file reuses the number of a different applied
  migration (for example, a renamed file). Fix the file instead of editing
  `schema_migrations`.
- **Validation before touching the database:** file names must match
  `NNN_description.sql` (three digits, an underscore, then lowercase letters,
  digits, or underscores). Numbers must be unique, and files must contain at
  least one statement. A missing or empty directory is an error. Files that do
  not end in `.sql` are ignored.
- If no database connection is available at startup, the API makes 30
  attempts, one second apart, before giving up.

### Adding a migration

1. Create the next file, for example `priv/migrations/007_add_device_notes.sql`:

   ```sql
   -- 007: free-form notes per device.
   ALTER TABLE devices ADD COLUMN IF NOT EXISTS notes TEXT;
   ```

2. From the repository root, run
   `docker build -f backend/Dockerfile --target test .`. The unit tests load
   and parse every
   bundled migration, so malformed names and duplicate numbers fail here.
3. Rebuild and restart the API (`docker compose up --build -d`). The log
   reports `Applied migration 007_add_device_notes`.

Rules for migration files:

- Never edit, rename, or delete a migration that has been applied anywhere.
  Add a new one instead.
- Plain SQL only, no `psql` meta-commands. Statements are split on top-level
  semicolons. Semicolons inside quotes, `$$`/`$tag$` bodies, and comments are
  handled, but SQL-standard `BEGIN ATOMIC ... END` bodies are not, so use a
  dollar-quoted body.
- Do not use `BEGIN`, `COMMIT`, `ROLLBACK`, or other transaction control
  statements (they are rejected). Every run is already one transaction, so
  statements that cannot run inside a transaction block, such as
  `CREATE INDEX CONCURRENTLY` or `VACUUM`, are not supported.
- A top-level statement must not return a column type the driver cannot
  decode, such as `void`. Call those functions as
  `SELECT 1 FROM set_chunk_time_interval(...)` or with `PERFORM` inside a `DO`
  block. Otherwise the run fails without committing anything.

Inspect the applied migrations:

```sh
docker compose exec -T db psql -U pet_tracker -d pet_tracker \
  -c "SELECT version, checksum, applied_at FROM schema_migrations ORDER BY version;"
```

### Upgrading a database created before migrations

Earlier versions created the schema with a first-boot script,
`db/init/001_schema.sql`. That script ran only when the data volume was
created, and `docker-compose.yml` no longer mounts it. Its statements are now
`001_initial_schema.sql`, unchanged and still idempotent, so no manual step is
needed. On first startup against such a database, the API re-applies `001` as
a no-op, applies `002` to `004`, and records them. Existing data is
untouched.

Migration `003` gives existing devices the default configuration, battery tier
`normal`, and no token (`token_hash` is `NULL`), so their collars keep
uploading without a token until one is issued with `rotate-token`.

Migration `004` adds owner accounts and sessions. Existing devices get
`owner_id = NULL`, `map_visibility = 'community'`, and
`approximate_location = true`, and their last position is backfilled from
their newest telemetry point. A device without an owner keeps ingesting
telemetry, but no owner can see it (it is not listed, its endpoints return
`404`, and it is not on the community map). There is no claim flow yet:
assign it in SQL if needed, for example
`UPDATE devices SET owner_id = (SELECT id FROM owners WHERE email = 'me@example.com') WHERE hardware_id = 'collar-001';`.

## Schema notes

Tables:

- **`devices`**: registered collars. `hardware_id` is unique. Migration `003`
  added `token_hash` (SHA-256 hex of the collar token, `NULL` for legacy
  devices), the configuration columns with `CHECK` constraints for every
  bound and cross-field rule (`devices_intervals_order`,
  `devices_stationary_max_ge_normal`, `devices_gnss_timeouts_order`),
  `config_version`, and `battery_tier` / `battery_tier_updated_at`.
  Migration `004` added `owner_id` (references `owners`, `ON DELETE
  CASCADE`; `NULL` only for devices created before `004`), `map_visibility` (`community`, `private`, or `lost_only`),
  `approximate_location`, and the last position used by the community map
  (`last_lat`, `last_lng`, a `GEOGRAPHY(POINT, 4326)` `last_location`, and
  `last_recorded_at`), with an index on `owner_id` and a partial GiST index
  on `last_location` for devices that are not private.
- **`owners`**: owner accounts. `email` is unique and stored lowercased;
  `password_hash` is the PBKDF2 PHC string.
- **`owner_sessions`**: the SHA-256 of each session token (primary key), its
  owner (`ON DELETE CASCADE`), `created_at`, and `expires_at`, with indexes on
  `owner_id` and `expires_at`.
- **`telemetry`**: a TimescaleDB hypertable partitioned by `recorded_at`, with
  primary key `(device_id, recorded_at)`. Each row stores raw `latitude` and
  `longitude` for cheap reads, plus a `GEOGRAPHY(POINT, 4326)` `location` with
  a GiST index for spatial queries. The primary key index serves both
  latest-position lookups (scanned backwards) and history lookups. Migration
  `002` dropped the redundant `idx_telemetry_device_recorded_desc` index on
  `(device_id, recorded_at DESC)`.
- **`safe_zones`**: circular zones defined by a `GEOGRAPHY` center and
  `radius_m`. There is a GiST index on `center` and a partial index on active
  zones per device.
- **`safe_zone_states`**: the last known inside/outside state per device and
  zone. `updated_at` is the `recorded_at` of the newest point that set it.
- **`alerts`**: boundary crossings and battery alerts. Zone alerts are kept
  when their zone is deleted (`safe_zone_id` is set to `NULL`); battery alerts
  never have a zone. `acknowledged_at` is set by the ack endpoint.
- **`push_subscriptions`** (migration `006`): an owner's browser Web Push
  subscriptions: `endpoint`, `p256dh`, `auth` (canonical unpadded base64url),
  optional `user_agent`. `UNIQUE (owner_id, endpoint)`; `ON DELETE CASCADE`
  from `owners`; index on `owner_id`.
- **`webhooks`** (migration `006`): an owner's webhooks: `name`, `url`,
  `secret` (`CHECK (char_length(secret) >= 32)`), `active`. `ON DELETE
  CASCADE` from `owners`; index on `owner_id`.
- **`alert_deliveries`** (migration `006`): the delivery outbox, one row per
  alert and target: `channel` (`web_push` or `webhook`), `target_id` (the
  subscription or webhook; no foreign key, since it points at either table),
  `idempotency_key` (the alert id), `status` (`pending`, `delivered`,
  `dead_letter`), `attempts`, `max_attempts`, `next_attempt_at` (when due, or
  the end of the worker's lease), `last_status_code`, `last_error`,
  `delivered_at`, `dead_lettered_at`. `UNIQUE (alert_id, channel, target_id)`
  makes enqueueing idempotent; `ON DELETE CASCADE` from `owners` and
  `alerts`. A partial index on `(next_attempt_at, created_at) WHERE status =
  'pending'` serves the worker, and `(owner_id, created_at DESC)` the listing.
- **`schema_migrations`**: applied migrations (see
  [Database migrations](#database-migrations)).

PostGIS points are always built as `ST_MakePoint(longitude, latitude)`.

Verify the extensions and the hypertable:

```sh
docker compose exec -T db psql -U pet_tracker -d pet_tracker \
  -c "SELECT hypertable_name FROM timescaledb_information.hypertables;" \
  -c "SELECT extname, extversion FROM pg_extension;"
```

## Project layout

```
backend/
├── Dockerfile                 # builder → test (opt-in) → runtime (erlang:28.4.1-alpine, non-root);
│                              # build context: the repository root
├── Dockerfile.dockerignore    # context allowlist: backend sources + ../protocol/vectors
├── docker-compose.yml         # db (TimescaleDB + PostGIS) and api services
├── scripts/simulate_collar.py # end-to-end simulator: owners, tenant isolation, community map
│                              # (+ --verify-ws WebSocket checks)
├── scripts/simulate_community.py # five demo owners and ten live pets for the community map
│                              # (+ --verify multi-user checks)
├── scripts/verify_deliveries.py # fake receiver: Web Push and webhook delivery end to end
├── priv/
│   ├── migrations/            # versioned SQL migrations (NNN_description.sql), applied at startup
│   └── static/                # live map: index.html, styles.css, app.js, auth.js (sign-in),
│                              # community.js (community layer), api.js, ... (Leaflet + OSM)
├── src/
│   ├── pet_tracker.gleam      # entrypoint: config, pog pool, migrations, then PubSub,
│   │                          # the delivery worker and mist
│   ├── pet_tracker_crypto_ffi.erl  # OTP crypto: PBKDF2-HMAC-SHA256, P-256 (ECDH, ES256), AES-128-GCM
│   ├── pet_tracker_http_ffi.erl    # outgoing HTTPS POSTs through OTP's httpc (no redirects)
│   └── pet_tracker/
│       ├── config.gleam       # environment variables
│       ├── domain/            # pure types, validation, JSON encoding, geofence and battery
│       │                          # state machines, device config and token rules, owners,
│       │                          # passwords, sessions, sharing, community map fuzzing,
│       │                          # VAPID, RFC 8291 Web Push, webhook signing, delivery retries
│       ├── db.gleam, db/      # parameterised SQL queries per table
│       │   └── migrations.gleam  # migration runner: discovery, statement splitter, checksums, lock
│       ├── ingest.gleam       # transactional telemetry pipeline: auth, geofences, battery tier,
│       │                          # alert delivery outbox
│       ├── delivery_worker.gleam  # supervised actor: sends Web Push and webhook deliveries, retries
│       ├── http_client.gleam  # outgoing requests (the worker takes an injectable Sender)
│       ├── pubsub.gleam       # supervised PubSub actor: events, filters, subscriber monitors
│       ├── ws.gleam           # WebSocket routes in front of wisp (mist.websocket)
│       ├── web.gleam          # context, middleware (owner authentication, origin checks), JSON helpers
│       ├── router.gleam       # path/method dispatch, live map and static files
│       └── handlers/          # one module per resource (auth, devices, community, ...);
│                                  # publish events after writes
└── test/                      # gleeunit unit tests, including protocol_vectors_test.gleam
                               # (the shared ../protocol/vectors/*.json)
```
