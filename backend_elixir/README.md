# Pet Tracker backend (Elixir)

An Elixir/Phoenix port of the Gleam backend in [`../backend/`](../backend/),
with the same wire protocol, database schema and behaviour. The Gleam backend
stays the reference and is not modified; this one is being brought to parity
in steps:

| PR | Scope |
| --- | --- |
| **1 (this)** | Mix project, Docker/Compose/CI, configuration, migrations, domain modules, `GET /health`, the live map (`/`, `/static/*`), collar telemetry ingestion (`POST /api/v1/telemetry`, `POST /api/v1/telemetry/batch`) |
| 2-4 | Owner accounts and sessions, the dashboard API, safe zones, the community map, WebSocket live updates, alert delivery (Web Push, webhooks) |

Routes that are not ported yet answer `404 {"error":"Not found"}`.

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

This is what CI's `elixir-unit` job runs. The unit tests need no database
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
lib/pet_tracker/db/*.ex           SQL for devices, telemetry, geofences, alerts, deliveries
lib/pet_tracker/domain/*.ex       pure domain logic (domain/*.gleam)
lib/pet_tracker/ingest.ex         transactional telemetry ingestion (ingest.gleam)
lib/pet_tracker_web/              endpoint, router, plugs, controllers (router.gleam, web.gleam, handlers/)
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

  Live WebSocket events and the delivery worker that drains the outbox come
  in later PRs.
