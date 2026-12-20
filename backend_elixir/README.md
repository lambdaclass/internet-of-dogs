# Pet Tracker backend (Elixir)

An Elixir/Phoenix port of the Gleam backend in [`../backend/`](../backend/),
with the same wire protocol, database schema and behaviour. The Gleam backend
stays the reference and is not modified; this one is being brought to parity
in steps:

| PR | Scope |
| --- | --- |
| 1 | Mix project, Docker/Compose/CI, configuration, migrations, domain modules, `GET /health`, the live map (`/`, `/static/*`), collar telemetry ingestion (`POST /api/v1/telemetry`, `POST /api/v1/telemetry/batch`) |
| **2 (this)** | Owner accounts and sessions (`/api/v1/auth/*`), the dashboard API (devices, config, sharing, Lost reports, token rotation, latest/history, alerts, safe zones), the community map (`GET /api/v1/community/pets`), live updates over PubSub and WebSockets (`/api/v1/ws`, `/api/v1/devices/:id/ws`), CI's `elixir-e2e` job |
| 3-4 | Alert delivery: Web Push subscriptions and the VAPID key (`/api/v1/push/*`), webhooks (`/api/v1/webhooks*`), the delivery log (`/api/v1/deliveries`) and the worker that drains the `alert_deliveries` outbox |

Routes that are not ported yet (only the alert delivery ones now) answer
`404 {"error":"Not found"}`. Ingestion already fills the delivery outbox,
which the Gleam backend can drain from the same database.

Stack: [Phoenix](https://www.phoenixframework.org/) (router and controllers
only: no LiveView, HTML views or asset pipeline, so no Node) on
[Bandit](https://github.com/mtrudel/bandit), Ecto SQL with Postgrex (raw
parameterised SQL, the same statements as the Gleam backend, no Ecto
schemas), Phoenix.PubSub, WebSockAdapter and Jason. Elixir 1.20.5 on Erlang/OTP
28.5 (`hexpm/elixir:1.20.5-erlang-28.5.0.10-alpine-3.25.1`).

## Running it

```sh
# From the repository root: TimescaleDB + the API on http://localhost:8081
docker compose -f backend_elixir/docker-compose.yml up --build -d --wait
curl -s localhost:8081/health
```

The stack is named `pet-tracker-elixir` and has its own database volume, and
it defaults to host ports `8081` (API) and `5433` (database). So it runs side
by side with the Gleam stack (`pet-tracker`, ports `8080`/`5432`). Override
the ports with `API_PORT` and `DB_EXTERNAL_PORT`. When running more than one
copy (for example from several git worktrees), give each its own project
name with `-p`, because `down -v` deletes that project's database volume.

### Demo and end-to-end checks

The E2E scripts of the Gleam backend run unmodified against this one; point
them at port 8081 with `--base-url`. From the repository root:

```sh
# One-click demo logins and the user switcher in the web map
DEMO_MODE=true docker compose -f backend_elixir/docker-compose.yml up --build -d --wait

# Five demo owners and ten pets (password "demo-pet-tracker", local demo
# only), then open http://localhost:8081/ and pick an account
python3 backend/scripts/simulate_community.py --base-url http://localhost:8081

# The checks CI's elixir-e2e job runs (each exits 0 when everything passes)
python3 backend/scripts/simulate_collar.py --base-url http://localhost:8081 --interval 0 --verify-ws \
  --owner-email ci-owner@example.com --owner-password ci-only-password-not-a-secret
python3 backend/scripts/simulate_community.py --base-url http://localhost:8081 --interval 0 --verify
python3 backend/scripts/privacy_probe.py --base-url http://localhost:8081 --verify

docker compose -f backend_elixir/docker-compose.yml down -v   # deletes the stack's database
```

`backend/scripts/verify_deliveries.py` needs the delivery worker, which
arrives in a later PR.

### Configuration

Every environment variable of `backend/docker-compose.yml` is supported with
the same meaning, defaults, bounds and error messages (`PORT`, `DB_*`,
`SECRET_KEY_BASE`, `APP_ENV`, `DEMO_MODE`, `COOKIE_SECURE`, `VAPID_*`,
`DELIVERY_*`, `ALLOW_INSECURE_DELIVERY_URLS`; see
[`lib/pet_tracker/config.ex`](lib/pet_tracker/config.ex)). `APP_ENV=production`
refuses to start with a missing, short or development `SECRET_KEY_BASE`, or
with `DEMO_MODE` on.

## Tests

```sh
# From the repository root: format check, warnings-as-errors build, unit tests
docker build -f backend_elixir/Dockerfile --target test .
```

This is what CI's `elixir-unit` job runs. CI's `elixir-e2e` job starts
this directory's Compose stack and runs the checks of the previous section,
plus the schema checks and a restart (migrations must be idempotent, and
sessions and devices must survive it). The unit tests need no database
(`config/test.exs` starts neither the Repo, nor the migrations, nor the HTTP
listener). They include ports of the Gleam unit tests and
[`test/pet_tracker/protocol_vectors_test.exs`](test/pet_tracker/protocol_vectors_test.exs),
which checks every vector in [`../protocol/vectors/`](../protocol/vectors/)
the way the Gleam suite does.

With a local Elixir install, `mix deps.get && mix test` works from this
directory once `priv/migrations` and `priv/static` exist. Copy or symlink
them from `../backend/priv/`; they are gitignored here.

## Layout

```
lib/pet_tracker/config.ex         environment configuration (config.gleam)
lib/pet_tracker/repo.ex           Ecto repo (PostgreSQL pool)
lib/pet_tracker/db/migrations.ex  migration runner (db/migrations.gleam)
lib/pet_tracker/db/migrator.ex    startup migration step, retried while the DB comes up
lib/pet_tracker/db/*.ex           SQL for owners, devices, safe zones, telemetry, geofences,
                                  alerts, deliveries, the community map (db/*.gleam)
lib/pet_tracker/domain/*.ex       pure domain logic (domain/*.gleam)
lib/pet_tracker/ingest.ex         transactional telemetry ingestion (ingest.gleam)
lib/pet_tracker/events.ex         live events over Phoenix.PubSub (pubsub.gleam)
lib/pet_tracker_web/              endpoint, router, plugs, controllers (router.gleam, web.gleam, handlers/)
lib/pet_tracker_web/auth.ex       owner sessions and the same-origin check (web.gleam)
lib/pet_tracker_web/live_socket.ex
lib/pet_tracker_web/controllers/live_socket_controller.ex
                                  WebSocket live updates (ws.gleam)
```

## Parity notes

* **Schema and migrations.** The SQL files are not copied into this
  directory: the Docker build bundles `backend/priv/migrations` into the
  release, and the live map from `backend/priv/static`. The runner matches
  the Gleam one:
  * the same `schema_migrations` table, advisory lock key, lexical ordering
    and statement splitter;
  * lowercase SHA-256 checksums, with checksum-mismatch and renamed-file
    detection;
  * one transaction per run, and up to 30 attempts one second apart while
    the database starts;
  * the same log lines. The HTTP listener only starts after migrations
    succeed.

  Either backend can therefore run against a database the other one
  migrated.
* **JSON.** Response bodies are byte-for-byte the same:
  * key order (`Jason.OrderedObject`);
  * float formatting (shortest round-trip, like Gleam's `float.to_string`);
  * timestamps (RFC 3339; fractional seconds only when non-zero);
  * `content-type: application/json; charset=utf-8`;
  * error bodies are always `{"error": "..."}`, including the 500 of a crash.

  Decode errors use the same messages and field paths, for example
  `Missing required field: points.0.longitude`.
* **No `Plug.Parsers`.** As in the Gleam backend, a request body is only read
  by the handler that takes one, after routing. Method (`405` + `allow`) and
  route (`404`) checks therefore come first. The `Content-Type` check (`415`
  + `accept`), the 8,000,000-byte limit (`413`) and the JSON parse (`400`)
  behave exactly as `web.require_json`.
* **Paths.** Segments are matched raw after dot-segment resolution, as
  `wisp.path_segments` does (`/api/../health` is `/health`; `/heal%74h` is
  unknown). HEAD is answered as GET. Static files reproduce
  `wisp.serve_static`: the MIME table, `ETag`/`If-None-Match`, ranges and
  traversal protection.
* **Ingestion** runs in one transaction with the device row locked
  `FOR NO KEY UPDATE`. In order, per upload:
  * token check: `404`, `401` + `www-authenticate: Bearer`, `403`;
  * per point, oldest first: store with duplicate detection (`409` with
    the piggybacked `config` when nothing new was stored), circle and
    polygon geofences in PostGIS, battery tier hysteresis, alerts, and
    `alert_deliveries` outbox rows for the owner's push subscriptions and
    active webhooks;
  * `last_location`, never moved backwards;
  * the community map projection (`devices.community_*`), fuzzed with the
    same HMAC as the Gleam backend.

  After the transaction commits, the handler publishes one
  `telemetry_ingested` event per stored point and the community map
  change, if any. The delivery worker that drains the outbox comes in a
  later PR.
* **Owner auth.** The same PBKDF2-SHA256 hashes (600,000 iterations, PHC
  strings), so accounts work with either backend. Sessions are
  `pts_` + 64 hex digits, stored as SHA-256 digests in `owner_sessions`, and
  accepted as `Authorization: Bearer` or the `pt_session` cookie
  (`HttpOnly`, `SameSite=Lax`, `Secure` per `COOKIE_SECURE`). A cookie on a
  state-changing request must be same-origin (`403 Cross-origin request
  rejected`). A missing or unknown session is `401` +
  `www-authenticate: Bearer` before any body or id is validated. Unknown
  emails cost one full PBKDF2 derivation, like wrong passwords. Session
  responses are `cache-control: no-store`.
* **Dashboard API.** Every route, status, error message, `405` `allow`
  header and JSON shape of the Gleam handlers. Another owner's device is a
  `404`, exactly like a missing one. Device writes lock the row in a
  transaction; sharing and Lost-report changes recompute the community
  projection in the same `UPDATE`, as the Gleam SQL does. The PostGIS
  polygon checks (`400` for invalid or oversized rings) and the community
  queries (bounding box, radius, `lost_only`, the owner's own pets
  excluded) are the Gleam SQL.
* **Live updates.** `PetTracker.Events` publishes the same 11 event types
  as `pubsub.gleam`, with the same JSON frames, to `Phoenix.PubSub` topics
  per owner (`owner:<id>`), per device (`owner:<id>:device:<id>`) and for
  the community map (`community`). Each subscription carries its filter to
  a `Phoenix.PubSub.Sender`, so delivery is filtered per subscriber the way
  the Gleam actor filters it: an owner never receives another owner's
  private events or community frames about their own pets. The WebSocket
  handshake runs the Gleam checks in the same order: method (`405`, also
  for `HEAD`), same origin (`403`), session (`401`), device (`400`/`404`),
  upgrade (`426` + `upgrade: websocket`). The socket subscribes before it
  sends `{"type":"connected"}`, answers the text frame `ping` with
  `{"type":"pong"}`, has no idle timeout (like mist), and closes if the
  PubSub server restarts, so the client reconnects.
