# pet-tracker backend (prototype)

Telemetry backend for the pet-tracker GPS collar. It ingests GPS fixes, stores
them in a TimescaleDB hypertable, evaluates circular safe zones with PostGIS,
raises alerts when a pet leaves or re-enters a zone, and serves latest
position, history, and alerts over a JSON API. Changes are pushed live over
WebSockets, and a built-in OpenStreetMap web map shows every collar in real
time.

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
fails:

```sh
docker build --target test .
```

To iterate faster, mount the source tree into the Gleam image:

```sh
docker run --rm -v "$PWD":/app -w /app ghcr.io/gleam-lang/gleam:v1.15.2-erlang-alpine gleam test
```

GitHub Actions (`.github/workflows/ci.yml`) runs this build on every pull
request and push to `main`. It also runs an end-to-end job that starts the
Compose stack, checks the migrated schema, runs the collar simulator with
`--verify-ws`, and restarts the API to confirm that migrations are idempotent.

## Collar simulator

`scripts/simulate_collar.py` drives a full end-to-end scenario against a
running stack:

1. Checks health.
2. Registers a device (with a unique generated `hardware_id`, so repeated runs work).
3. Creates a 150 m safe zone.
4. Sends 8 GPS points: 3 inside, 3 outside, and 2 back inside.
5. Asserts that geofence status, alerts, the latest position, history, and the alert list are correct.

It exits `0` when every check passes and `1` on the first failure.

```sh
python3 scripts/simulate_collar.py                  # 0.3 s between points
python3 scripts/simulate_collar.py --interval 0     # as fast as possible
python3 scripts/simulate_collar.py --interval 1     # slow enough to watch on the live map
python3 scripts/simulate_collar.py --interval 0 --verify-ws   # also verify WebSocket events
python3 scripts/simulate_collar.py --base-url http://localhost:8080 \
  --device-name Luna --hardware-id collar-001
```

`--verify-ws` adds WebSocket checks. The simulator uses a small RFC 6455
client built on the Python standard library. It:

1. Opens `/api/v1/ws` before registering the device, and
   `/api/v1/devices/:id/ws` right after.
2. Runs the scenario above.
3. Creates a short-lived decoy device, adds a zone and a point to it, then
   deletes both.
4. Asserts that `/api/v1/ws` received `device_created`, `safe_zone_created` and
   all 8 `telemetry` events for the device, each identical to the REST response
   plus a `type` field, including the `exited_safe_zone` and
   `entered_safe_zone` alerts. It must also have received all five of the
   decoy's events.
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
| `safe_zone_deleted` | `DELETE /api/v1/devices/:id/safe-zones/:zone_id` | `{"type": "safe_zone_deleted", "device_id": "<uuid>", "safe_zone_id": "<uuid>"}` |
| `telemetry` | `POST /api/v1/telemetry` | `{"type": "telemetry", "telemetry": {...}, "geofence_status": [...], "alerts_triggered": [...]}` |

`<device>` and `<safe zone>` have the same shape as the REST responses. A
`telemetry` event has exactly the same fields as the `POST /api/v1/telemetry`
response, plus `type`. Deleting a device does not emit `safe_zone_deleted` for
its zones; clients should drop them along with the device.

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
| `POST` | `/api/v1/devices` | 201 | 400, 409 (duplicate `hardware_id`), 415 |
| `GET` | `/api/v1/devices` | 200 | |
| `GET` | `/api/v1/devices/:id` | 200 | 400 (malformed UUID), 404 |
| `DELETE` | `/api/v1/devices/:id` | 204 | 400, 404 |
| `POST` | `/api/v1/devices/:id/safe-zones` | 201 | 400, 404 |
| `GET` | `/api/v1/devices/:id/safe-zones` | 200 | 400, 404 |
| `DELETE` | `/api/v1/devices/:id/safe-zones/:zone_id` | 204 | 400, 404 |
| `POST` | `/api/v1/telemetry` | 201 | 400, 404 (unknown device), 409 (duplicate `recorded_at`) |
| `GET` | `/api/v1/devices/:id/latest` | 200 | 400, 404 (unknown device or no telemetry) |
| `GET` | `/api/v1/devices/:id/history` | 200 | 400, 404 |
| `GET` | `/api/v1/devices/:id/alerts` | 200 | 400, 404 |
| `GET` | `/api/v1/ws` | 101 (WebSocket) | 403, 405, 426 |
| `GET` | `/api/v1/devices/:id/ws` | 101 (WebSocket) | 400, 403, 404, 405, 426 |

A known path called with the wrong method returns `405` with an `allow` header.
Unknown paths return `404`. Request bodies must be sent with
`Content-Type: application/json`.

### Devices

```sh
curl -X POST http://localhost:8080/api/v1/devices \
  -H 'Content-Type: application/json' \
  -d '{"name": "Luna", "hardware_id": "collar-001"}'
# 201 {"id":"6af7...","name":"Luna","hardware_id":"collar-001","created_at":"2026-12-11T21:58:00.123456Z"}

curl http://localhost:8080/api/v1/devices          # {"devices": [...]}, newest first
curl http://localhost:8080/api/v1/devices/$DEVICE_ID
curl -X DELETE http://localhost:8080/api/v1/devices/$DEVICE_ID
```

`name` and `hardware_id` are trimmed and must not be empty. Deleting a device
also deletes its telemetry, safe zones, zone state, and alerts.

### Safe zones

```sh
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones \
  -H 'Content-Type: application/json' \
  -d '{"name": "Home Yard", "center_lat": -34.6037, "center_lng": -58.3816, "radius_m": 150}'
# 201 {"id":"...","device_id":"...","name":"Home Yard","center_lat":-34.6037,
#      "center_lng":-58.3816,"radius_m":150.0,"active":true,"created_at":"..."}

curl http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones   # {"safe_zones": [...]}
curl -X DELETE http://localhost:8080/api/v1/devices/$DEVICE_ID/safe-zones/$ZONE_ID
```

Validation rules:

- `center_lat` must be in `[-90, 90]` and `center_lng` in `[-180, 180]`.
- `radius_m` must be in `(0, 100000]` metres.
- Numbers may be sent as JSON integers or floats.

Deleting a zone keeps its past alerts, with `safe_zone_id` set to `null`.

### Telemetry ingestion

```sh
curl -X POST http://localhost:8080/api/v1/telemetry \
  -H 'Content-Type: application/json' \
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
     "recorded_at": "2026-12-11T22:00:25Z", "created_at": "..."}
  ]
}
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
   concurrent pings from the same collar.
2. Insert the point with `ON CONFLICT DO NOTHING`. A duplicate
   `(device_id, recorded_at)` returns `409`, and geofences are not evaluated
   again.
3. Measure the stored point against every active safe zone with
   `ST_DWithin` / `ST_Distance` on `geography` (metres, WGS 84).
4. Compare the result with each zone's last known state in `safe_zone_states`:

   | Prior state | Observation | Effect |
   | --- | --- | --- |
   | none | any | Store the state, no alert |
   | inside | outside, newer | Update the state, `exited_safe_zone` alert |
   | outside | inside, newer | Update the state, `entered_safe_zone` alert |
   | same as observation | newer | Update the timestamp, no alert |
   | any | older than the stored state (late delivery) | Leave the state alone, no alert |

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

For alerts, `limit` must be in `1..500` (default `50`).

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
INFO Database schema is up to date: 2 migration(s) applied now, 0 already applied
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

1. Create the next file, for example `priv/migrations/003_add_device_notes.sql`:

   ```sql
   -- 003: free-form notes per device.
   ALTER TABLE devices ADD COLUMN IF NOT EXISTS notes TEXT;
   ```

2. Run `docker build --target test .`. The unit tests load and parse every
   bundled migration, so malformed names and duplicate numbers fail here.
3. Rebuild and restart the API (`docker compose up --build -d`). The log
   reports `Applied migration 003_add_device_notes`.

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
a no-op, applies `002`, and records both. Existing data is untouched.

## Schema notes

Tables:

- **`devices`**: registered collars. `hardware_id` is unique.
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
- **`alerts`**: boundary crossings, kept when their zone is deleted
  (`safe_zone_id` is set to `NULL`).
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
├── Dockerfile                 # builder → test (opt-in) → runtime (erlang:28.4.1-alpine, non-root)
├── docker-compose.yml         # db (TimescaleDB + PostGIS) and api services
├── scripts/simulate_collar.py # end-to-end simulator (+ --verify-ws WebSocket checks)
├── priv/
│   ├── migrations/            # versioned SQL migrations (NNN_description.sql), applied at startup
│   └── static/                # live map: index.html, styles.css, app.js (Leaflet + OSM)
├── src/
│   ├── pet_tracker.gleam      # entrypoint: config, pog pool, migrations, then PubSub and mist
│   └── pet_tracker/
│       ├── config.gleam       # environment variables
│       ├── domain/            # pure types, validation, JSON encoding, geofence state machine
│       ├── db.gleam, db/      # parameterised SQL queries per table
│       │   └── migrations.gleam  # migration runner: discovery, statement splitter, checksums, lock
│       ├── ingest.gleam       # transactional telemetry + geofence pipeline
│       ├── pubsub.gleam       # supervised PubSub actor: events, filters, subscriber monitors
│       ├── ws.gleam           # WebSocket routes in front of wisp (mist.websocket)
│       ├── web.gleam          # context, middleware, JSON helpers
│       ├── router.gleam       # path/method dispatch, live map and static files
│       └── handlers/          # one module per resource; publish events after writes
└── test/                      # gleeunit unit tests
```
