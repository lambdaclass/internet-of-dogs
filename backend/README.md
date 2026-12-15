# pet-tracker backend (prototype)

Telemetry backend for the pet-tracker GPS collar. It ingests GPS fixes (one
at a time or in batches from the collar's offline queue), stores them in a
TimescaleDB hypertable, evaluates circular safe zones with PostGIS, raises
alerts when a pet leaves or re-enters a zone or the battery runs low, and
serves latest position, history, and alerts over a JSON API. Each collar
authenticates with its own device token and receives its remote configuration
(tracking mode and intervals) in every upload response. Changes are pushed live
over WebSockets, and a built-in OpenStreetMap web map shows every collar in
real time.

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
| `SECRET_KEY_BASE` | insecure development value | Wisp signing key. Set a long random value outside local development |

The API itself reads `PORT`, `DB_HOST`, `DB_PORT`, `DB_NAME`, `DB_USER`,
`DB_PASSWORD`, `DB_POOL_SIZE`, and `SECRET_KEY_BASE`.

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
Compose stack, checks the migrated schema, runs the collar simulator with
`--verify-ws`, and restarts the API to confirm that migrations are idempotent.

## Collar simulator

`scripts/simulate_collar.py` drives the whole collar protocol against a running
stack, using only the Python standard library:

1. Checks health and registers a device (with a unique generated
   `hardware_id`, so repeated runs work), keeping the `device_token` that the
   API returns only once.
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

It exits `0` when every check passes and `1` on the first failure.

```sh
python3 scripts/simulate_collar.py                  # 0.3 s between points
python3 scripts/simulate_collar.py --interval 0     # as fast as possible
python3 scripts/simulate_collar.py --interval 1     # slow enough to watch on the live map
python3 scripts/simulate_collar.py --interval 0 --verify-ws   # also verify WebSocket events
python3 scripts/simulate_collar.py --base-url http://localhost:8080 \
  --device-name Luna --hardware-id collar-001
# Drive a device created elsewhere (e.g. in the dashboard):
python3 scripts/simulate_collar.py --device-id $DEVICE_ID --device-token ptk_...
```

With `--device-id`, the simulator skips registration and token rotation, sends
its points after the device's latest one, and only checks what it created.
Pass `--device-token` if the device has a token (`has_token: true`).

`--verify-ws` adds WebSocket checks. The simulator uses a small RFC 6455
client built on the Python standard library. It:

1. Opens `/api/v1/ws` before registering the device, and
   `/api/v1/devices/:id/ws` right after.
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

## Live map

Open <http://localhost:8080/> in a browser, then run the simulator slowly
enough to watch:

```sh
python3 scripts/simulate_collar.py --interval 1
```

The page is served by the Gleam application itself from `priv/static/`
(`index.html`, `styles.css`, `app.js`). It loads Leaflet 1.9.4 from unpkg
(pinned with SRI hashes) and standard OpenStreetMap raster tiles, so the
browser needs internet access.

- **Connection indicator:** shows `Connected`, `Reconnecting...` (exponential
  backoff from 0.5 s up to 10 s) or `Disconnected` (browser offline).
- **Devices panel:** a card per device with a status badge (`Inside`,
  `Outside`, or `No fix`), battery, distance to the nearest safe zone center,
  and time of the last fix. Click a card to select the device and zoom to it.
  `Follow` (on by default) keeps the selected device centered as fixes arrive;
  dragging the map turns it off.
- **Map:** a colored marker per device with a details popup, the GPS trail,
  an accuracy ring, and safe zone circles drawn at their real radius. A zone
  is green while its device is inside it and red while it is outside.
- **Live alerts:** newest first. `exited_safe_zone` alerts are red and
  `entered_safe_zone` alerts are green.

If the page is opened before any device exists, it shows the simulator command
and centers on the first safe zone or fix that arrives.

On every (re)connect the page loads a full snapshot over REST: devices, safe
zones, the last 6 hours of history (at most 5000 points), and recent alerts.
After that, WebSocket events keep it current. Events that arrive while the
snapshot loads are buffered and replayed. Every API string is rendered with
`textContent` or passed to Leaflet as a DOM node, never as HTML. A Content
Security Policy restricts scripts, styles, and images to this server, unpkg,
and the OpenStreetMap tile server.

## WebSockets

| Endpoint | Receives |
| --- | --- |
| `ws://localhost:8080/api/v1/ws` | Every event |
| `ws://localhost:8080/api/v1/devices/:id/ws` | Only events about device `:id` |

```sh
# Any WebSocket client works, for example websocat:
websocat ws://localhost:8080/api/v1/ws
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

`<device>`, `<safe zone>`, `<device config>`, and `<alert>` have the same shape
as the REST responses. `device_created` never carries the device token, and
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
| `404` | The device does not exist |
| `405` | The method is not `GET` (`allow: GET`) |
| `403` | The request has an `Origin` header that does not match its `Host` |
| `426` | A plain HTTP request without `Upgrade: websocket` |

The `Origin` check blocks cross-site WebSocket hijacking, because browsers do
not apply CORS to WebSockets. Clients that send no `Origin` header, such as
scripts and CLI tools, are allowed. A device-scoped socket stays open after its
device is deleted; it just receives no further events.

**How it works:** `pubsub.gleam` is an OTP actor registered under a name and
started by the application supervisor before the HTTP server. Each WebSocket
process subscribes itself with a filter: all devices, or one device. The actor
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
| `POST` | `/api/v1/devices` | 201 (includes `device_token`) | 400, 409 (duplicate `hardware_id`), 415 |
| `GET` | `/api/v1/devices` | 200 | |
| `GET` | `/api/v1/devices/:id` | 200 | 400 (malformed UUID), 404 |
| `DELETE` | `/api/v1/devices/:id` | 204 | 400, 404 |
| `POST` | `/api/v1/devices/:id/rotate-token` | 200 | 400, 404 |
| `GET` | `/api/v1/devices/:id/config` | 200 | 400, 404 |
| `PATCH` | `/api/v1/devices/:id/config` | 200 | 400 (invalid field or rule), 404, 415 |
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
| `GET` | `/api/v1/ws` | 101 (WebSocket) | 403, 405, 426 |
| `GET` | `/api/v1/devices/:id/ws` | 101 (WebSocket) | 400, 403, 404, 405, 426 |

A known path called with the wrong method returns `405` with an `allow` header
(for example `allow: GET, PATCH` on `/config`). Unknown paths return `404`.
Request bodies must be sent with `Content-Type: application/json`. The two
telemetry endpoints are the only ones that require a device token (see
[Collar authentication](#collar-authentication)); the dashboard endpoints have
no authentication yet.

### Devices

```sh
curl -X POST http://localhost:8080/api/v1/devices \
  -H 'Content-Type: application/json' \
  -d '{"name": "Luna", "hardware_id": "collar-001"}'

curl http://localhost:8080/api/v1/devices          # {"devices": [...]}, newest first
curl http://localhost:8080/api/v1/devices/$DEVICE_ID
curl -X DELETE http://localhost:8080/api/v1/devices/$DEVICE_ID
```

A device:

```json
{
  "id": "6af7...", "name": "Luna", "hardware_id": "collar-001",
  "created_at": "2026-12-11T21:58:00.123456Z",
  "has_token": true,
  "battery_tier": "normal",
  "config": {"device_id": "6af7...", "config_version": 1, "tracking_mode": "normal", "...": "..."}
}
```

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
- Deleting a device also deletes its telemetry, safe zones, zone state, and
  alerts.

### Safe zones

```sh
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones \
  -H 'Content-Type: application/json' \
  -d '{"name": "Home Yard", "center_lat": -34.6037, "center_lng": -58.3816, "radius_m": 150}'
# 201 {"id":"...","device_id":"...","name":"Home Yard","center_lat":-34.6037,
#      "center_lng":-58.3816,"radius_m":150.0,"active":true,"created_at":"..."}

curl http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones   # {"safe_zones": [...]}

curl -X PATCH http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones/$ZONE_ID \
  -H 'Content-Type: application/json' \
  -d '{"name": "Home Yard + Garden", "radius_m": 200}'
# 200 <safe zone>

curl -X DELETE http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones/$ZONE_ID
```

Validation rules:

- `center_lat` must be in `[-90, 90]` and `center_lng` in `[-180, 180]`.
- `radius_m` must be in `(0, 100000]` metres.
- Numbers may be sent as JSON integers or floats.

`PATCH` accepts any non-empty subset of `name`, `center_lat`, `center_lng`,
`radius_m`, and `active`, validated with the same rules. Unknown fields, wrong
types, and `null` values return `400`; the read-only `id`, `device_id`, and
`created_at` are ignored. The PostGIS `center` is recomputed from the merged
coordinates. When the center, radius, or `active` flag changes, the zone's
stored inside/outside state is cleared, so the next point for that zone sets a
new baseline without an alert (a zone that moved or was re-enabled does not
report a crossing the pet never made). A missing device or a zone of another
device returns `404`.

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
4. Measure the stored point against every active safe zone with
   `ST_DWithin` / `ST_Distance` on `geography` (metres, WGS 84).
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
INFO Database schema is up to date: 3 migration(s) applied now, 0 already applied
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

1. Create the next file, for example `priv/migrations/004_add_device_notes.sql`:

   ```sql
   -- 004: free-form notes per device.
   ALTER TABLE devices ADD COLUMN IF NOT EXISTS notes TEXT;
   ```

2. From the repository root, run
   `docker build -f backend/Dockerfile --target test .`. The unit tests load
   and parse every
   bundled migration, so malformed names and duplicate numbers fail here.
3. Rebuild and restart the API (`docker compose up --build -d`). The log
   reports `Applied migration 004_add_device_notes`.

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
a no-op, applies `002` and `003`, and records them. Existing data is
untouched.

Migration `003` gives existing devices the default configuration, battery tier
`normal`, and no token (`token_hash` is `NULL`), so their collars keep
uploading without a token until one is issued with `rotate-token`.

## Schema notes

Tables:

- **`devices`**: registered collars. `hardware_id` is unique. Migration `003`
  added `token_hash` (SHA-256 hex of the collar token, `NULL` for legacy
  devices), the configuration columns with `CHECK` constraints for every
  bound and cross-field rule (`devices_intervals_order`,
  `devices_stationary_max_ge_normal`, `devices_gnss_timeouts_order`),
  `config_version`, and `battery_tier` / `battery_tier_updated_at`.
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
├── scripts/simulate_collar.py # end-to-end simulator (+ --verify-ws WebSocket checks)
├── priv/
│   ├── migrations/            # versioned SQL migrations (NNN_description.sql), applied at startup
│   └── static/                # live map: index.html, styles.css, app.js (Leaflet + OSM)
├── src/
│   ├── pet_tracker.gleam      # entrypoint: config, pog pool, migrations, then PubSub and mist
│   └── pet_tracker/
│       ├── config.gleam       # environment variables
│       ├── domain/            # pure types, validation, JSON encoding, geofence and battery
│       │                          # state machines, device config and token rules
│       ├── db.gleam, db/      # parameterised SQL queries per table
│       │   └── migrations.gleam  # migration runner: discovery, statement splitter, checksums, lock
│       ├── ingest.gleam       # transactional telemetry pipeline: auth, geofences, battery tier
│       ├── pubsub.gleam       # supervised PubSub actor: events, filters, subscriber monitors
│       ├── ws.gleam           # WebSocket routes in front of wisp (mist.websocket)
│       ├── web.gleam          # context, middleware, JSON helpers
│       ├── router.gleam       # path/method dispatch, live map and static files
│       └── handlers/          # one module per resource; publish events after writes
└── test/                      # gleeunit unit tests, including protocol_vectors_test.gleam
                               # (the shared ../protocol/vectors/*.json)
```
