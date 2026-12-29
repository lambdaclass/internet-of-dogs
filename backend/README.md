# Internet of Dogs backend (prototype)

Telemetry backend for the Internet of Dogs GPS collar. It ingests GPS fixes (one
at a time or in batches from the collar's offline queue), stores them in a
TimescaleDB hypertable, evaluates circular safe zones with PostGIS, raises
alerts when a pet leaves or re-enters a zone or the battery runs low, and
serves latest position, history, and alerts over a JSON API. Each collar
authenticates with its own device token and receives its remote configuration
(tracking mode and intervals) in every upload response. Pet owners have
accounts, created the first time they sign in with Google or Apple (there are
no passwords; see [Sign in with Google and Apple](#sign-in-with-google-and-apple)
and the setup guide [../docs/oauth-setup.md](../docs/oauth-setup.md)): every
dashboard endpoint requires an owner session and only ever shows that owner's
devices. Owners can also opt their pets in to a community
map, where other owners see them at an approximate position (about 150 m). A
pet the owner explicitly reports lost is shown at its exact position until it
is found or the report expires; new pets appear only then (`lost_only` is the
default). A public [Community Lost & Found](#community-lost--found) needs no
account: anyone can see those lost pets and post lost and found dogs of their
own, with photos. Changes are pushed live over WebSockets, and a built-in
OpenStreetMap web map shows the collars in real time. Every alert is also
delivered outside the dashboard, at least once and keyed by the alert id:
to the owner's browsers through Web Push (VAPID, RFC 8291 encryption), to the
owner's iOS and Android apps through the Expo Push API, and to the owner's
webhooks as JSON signed with HMAC-SHA256, with retry backoff and a
dead-letter state (see [Alert delivery](#alert-delivery-web-push-mobile-push-and-webhooks)).
Platform operators (accounts listed in `ADMIN_EMAILS`) get a fleet-wide
admin console at `/admin` and an audited support API (see
[Platform admin](#platform-admin)).
The community map's threat model and hardening plan are in
[../research/location-privacy.md](../research/location-privacy.md); this
backend implements its phase P0 (see
[Sharing and the community map](#sharing-and-the-community-map)).

The collar-backend wire contract (request and response formats, the
piggybacked `config`, `DeviceConfig` bounds and rules, battery tiers, and the
status codes) is specified once, in
[../protocol/README.md](../protocol/README.md). Its golden vectors
(`protocol/vectors/*.json`) are read by this backend's `mix test`
([`test/internet_of_dogs/protocol_vectors_test.exs`](test/internet_of_dogs/protocol_vectors_test.exs))
and by the firmware's `cargo test`, so neither side can change the contract
alone. The sections below describe the backend's half (see
[Telemetry ingestion](#telemetry-ingestion) and
[Device configuration](#device-configuration)).

- **Language/runtime:** [Elixir](https://elixir-lang.org) 1.20 on the BEAM
  (Erlang/OTP 28.5), shipped as a `mix release`
- **HTTP:** [Phoenix](https://www.phoenixframework.org/) 1.8 (router and
  controllers only: no LiveView, HTML views or asset pipeline) on
  [Bandit](https://github.com/mtrudel/bandit); raw WebSockets via
  `WebSockAdapter`, fanned out by `Phoenix.PubSub`; JSON via Jason
- **Web map:** static HTML/CSS/JS served from `priv/static/`, using Leaflet
  1.9.4 and OpenStreetMap tiles (no Node.js or build step)
- **Database:** PostgreSQL 17 + TimescaleDB + PostGIS
  (`timescale/timescaledb-ha:pg17-all`) through Ecto SQL and Postgrex:
  explicit parameterised SQL, no Ecto schemas or Ecto migrations
- **Crypto and outgoing HTTP:** OTP's own `:crypto`, `:public_key`, `:ssl`
  and `:httpc` (P-256, AES-GCM, VAPID, Web Push, webhooks, and the OpenID
  Connect id_token checks and Apple client secret of Sign in with Google and
  Apple), with no third-party HTTP or crypto dependency

[Implementation notes](#implementation-notes) lists the details of the wire
format, the migrations, and request handling that clients and existing
databases depend on. A stack created before the
project was renamed needs its old Compose project name and credentials (see
[Upgrading a stack created before the rename](#upgrading-a-stack-created-before-the-rename)).

## Prerequisites

- Docker with Docker Compose v2

No local Elixir or Erlang installation is required: building, testing, and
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

Then open the live map at <http://localhost:8080/app> (`/` redirects there).

Stop the stack with `docker compose down`, or `docker compose down -v` to also
delete the database volume.

### Configuration

Compose reads these optional variables from the shell or a `backend/.env` file:

| Variable | Default | Purpose |
| --- | --- | --- |
| `API_PORT` | `8080` | Host port for the API |
| `DB_EXTERNAL_PORT` | `5432` | Host port for PostgreSQL |
| `POSTGRES_USER` / `POSTGRES_PASSWORD` / `POSTGRES_DB` | `internet_of_dogs` / `internet_of_dogs_dev` / `internet_of_dogs` | Database credentials, shared by `db` and `api` |
| `DB_POOL_SIZE` | `10` | Connection pool size |
| `SECRET_KEY_BASE` | insecure development value | The root of the community map's location key (`k_loc`, see [Sharing and the community map](#sharing-and-the-community-map)). Set a long random value outside local development |
| `APP_ENV` | `development` | `production` refuses to start unless `SECRET_KEY_BASE` is set, at least 32 characters long, and not the development value, at least one sign-in provider (Google or Apple) is configured, and `PUBLIC_BASE_URL` is `https://`; it also refuses `DEMO_MODE`, `DEV_AUTH_ENABLED`, `GOOGLE_OIDC_BASE_URL` and `APPLE_OIDC_BASE_URL` (see [Production startup checks](../docs/oauth-setup.md#production-startup-checks)), and makes `COOKIE_SECURE` default to `true` |
| `DEMO_MODE` | `false` | `true`/`1` or `false`/`0`. Reported by `GET /api/v1/auth/me`; enables `GET /api/v1/auth/demo-accounts` and `POST /api/v1/auth/demo-login` (one-click passwordless demo logins and the user switcher in the web map and the admin console). Refused with `APP_ENV=production` |
| `DEV_AUTH_ENABLED` | `false` | `true`/`1` or `false`/`0`. Enables `POST /api/v1/auth/dev-session`, the passwordless development sign-in that `scripts/*.py` and `host-sim vopr` use (see [Development sessions](#development-sessions-dev_auth_enabledtrue-only)); reported by `GET /api/v1/auth/providers`. Refused with `APP_ENV=production` |
| `COOKIE_SECURE` | `true` when `APP_ENV=production`, else `false` | `true`/`1` or `false`/`0`. Adds `Secure` to the session cookie (needed behind HTTPS) and enables the Apple sign-in's `pt_oauth_tx` cookie (`SameSite=None; Secure`) |
| `PUBLIC_BASE_URL` | `http://localhost:8080` (the container's `PORT`) outside production; unset in production | The external origin the OAuth redirect URIs are built on (`<PUBLIC_BASE_URL>/api/v1/auth/oauth/<provider>/callback`): an absolute `http://` or `https://` URL without a path. Must be `https://` with `APP_ENV=production` |
| `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` | unset (Google off) | The Google OAuth web client. Set both or neither |
| `APPLE_CLIENT_ID` / `APPLE_TEAM_ID` / `APPLE_KEY_ID` / `APPLE_PRIVATE_KEY` | unset (Apple off) | Sign in with Apple: the Services ID, Team ID, Key ID and the `.p8` P-256 key (PEM, `\n`-escaped, or base64). Set all four or none |
| `GOOGLE_OIDC_BASE_URL` / `APPLE_OIDC_BASE_URL` | unset | Test-only provider endpoint overrides for the fake provider of `scripts/verify_oauth.py`. Refused with `APP_ENV=production` |
| `VAPID_PUBLIC_KEY` / `VAPID_PRIVATE_KEY` | unset | The Web Push key pair, unpadded base64url: the 65-byte uncompressed P-256 public point and the 32-byte private scalar. Set both or neither; the public key must belong to the private key. Unset outside production: a random pair at every start (browsers must subscribe again after a restart). Unset with `APP_ENV=production`: Web Push is disabled (`503`), webhooks still work |
| `VAPID_SUBJECT` | `mailto:alerts@internet-of-dogs.local` | Contact sent to push services in every VAPID JWT (`sub`); must start with `mailto:` or `https://` |
| `DELIVERY_RETRY_BASE_MS` | `2000` | First retry delay of an alert delivery (`50..60000`); each retry doubles it, up to 5 minutes |
| `DELIVERY_MAX_ATTEMPTS` | `5` | Attempts per delivery before it is dead lettered (`1..20`) |
| `DELIVERY_POLL_MS` | `1000` | How often the delivery worker looks for due retries and leftover deliveries (`50..60000`) |
| `ALLOW_INSECURE_DELIVERY_URLS` | `true` unless `APP_ENV=production` | `true`/`1` or `false`/`0`. Whether webhook URLs, push endpoints and `EXPO_PUSH_URL` may use `http://`; when `false` they must use `https://` |
| `EXPO_PUSH_URL` | `https://exp.host/--/api/v2/push/send` | Where mobile push messages are posted: the Expo Push API, or a test receiver. Follows the webhook URL rules (absolute, host, no credentials or fragment, at most 2048 characters); must be `https://` unless `ALLOW_INSECURE_DELIVERY_URLS` is on, so a URL the worker would refuse stops startup instead |
| `EXPO_ACCESS_TOKEN` | unset | Sent as `Authorization: Bearer <token>` to `EXPO_PUSH_URL`. Needed only when the Expo project has enhanced push security on. Visible ASCII without spaces; never logged or echoed in errors |
| `COMMUNITY_REPORTS_PER_HOUR` / `COMMUNITY_UPDATES_PER_HOUR` / `COMMUNITY_FLAGS_PER_HOUR` | `10` / `60` / `30` | How many lost and found reports, updates (comments, sightings, links) and flags one owner, or one address without a session, may post per hour before `429` (see [Community Lost & Found](#community-lost--found)) |
| `TELEMETRY_UPLOADS_PER_MINUTE` | `1200` | How many uploads one collar token may send per minute, single and batch together, before `429` (see [Rate limits](#rate-limits)) |
| `AUTH_REQUESTS_PER_MINUTE` | `300` | How many sign-in requests one address, and account requests one owner, may send per minute before `429` (see [Rate limits](#rate-limits)) |
| `CORS_ALLOWED_ORIGINS` | unset (no origin) | Comma-separated origins (`https://app.example.com`, `http://localhost:5173`) whose pages may read the API's responses (see [Cross-origin requests](#cross-origin-requests-cors)). Entries are trimmed, blank ones skipped; each must be `http://` or `https://`, a host and optionally a port. A path, `null` or a wildcard stops startup |
| `TRUSTED_PROXY_COUNT` | `1` when `APP_ENV=production`, else `0` | How many reverse proxies in front of the API append to `X-Forwarded-For`: the address the limits above count by is that many entries from its end. With `0` the header is ignored. Too high a value lets clients choose their address; too low a value makes all visitors share one limit |
| `ADMIN_EMAILS` | unset (no admins) | Comma-separated emails of the platform admins. Entries are trimmed and lowercased, blank ones skipped, and each must be a valid account email. Listed accounts become admins when they are created (first Google or Apple sign-in, or a development session), or at the next start if they already exist; removing an email never demotes anyone (see [Admin accounts](#admin-accounts-admin_emails)) |

The API itself reads `PORT`, `DB_HOST`, `DB_PORT`, `DB_NAME`, `DB_USER`,
`DB_PASSWORD`, `DB_POOL_SIZE`, `SECRET_KEY_BASE`, `APP_ENV`, `DEMO_MODE`,
`DEV_AUTH_ENABLED`, `COOKIE_SECURE`, `ADMIN_EMAILS`, `TRUSTED_PROXY_COUNT`,
`CORS_ALLOWED_ORIGINS`, the `COMMUNITY_*_PER_HOUR` and `*_PER_MINUTE` limits,
the sign-in variables, and the delivery
variables above. Empty values count as unset. An invalid
value (for example `DEMO_MODE=yes`, a VAPID key of the wrong size, only one of
the two VAPID keys, only some of the `APPLE_*` variables,
`CORS_ALLOWED_ORIGINS=*`, or `ADMIN_EMAILS=ops@example`) or a failed production check stops
the API with exit status 1 and an `Invalid configuration: ...` message.
[../docs/oauth-setup.md](../docs/oauth-setup.md) walks through creating the
Google and Apple credentials and lists every sign-in setting and production
check.
Outside production an unset `SECRET_KEY_BASE` is replaced by a random key at
every start, which also moves every approximate community position (each
pet's stored anchor is recomputed with the new key at its next fix or sharing
change).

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

### Upgrading a stack created before the rename

The project was called `pet-tracker` until the repository was renamed to
`internet-of-dogs`. Stacks created before then differ in five ways:

- **Compose project and volume.** The project was `pet-tracker`, so its data
  lives in the `pet-tracker_timescaledb_data` volume. Compose names volumes
  after the project, so a plain `docker compose up -d` now starts an empty
  `internet-of-dogs_timescaledb_data` volume instead.
- **Database credentials.** The defaults were `pet_tracker` /
  `pet_tracker_dev` / `pet_tracker`. PostgreSQL applies `POSTGRES_*` only
  when it initializes an empty data directory, so an existing database keeps
  its original role, password, and name.
- **Webhook headers.** Deliveries were signed with `X-PetTracker-*` headers
  and sent with `User-Agent: pet-tracker-webhooks/1.0`. Receivers must read
  the `X-Internet-Of-Dogs-*` headers [below](#webhooks) instead.
- **Browser state.** The web map's notification toggle is stored under a new
  `localStorage` key, so it starts off once in each browser.
- **Release name.** The OTP application and release are `internet_of_dogs`,
  so the image's start script is `/app/bin/internet_of_dogs`. Update any
  command or entrypoint override that called `/app/bin/pet_tracker`.

To keep serving an existing database, pin its old names in `backend/.env`
(`COMPOSE_PROJECT_NAME` takes precedence over the `name:` in
`docker-compose.yml`):

```sh
COMPOSE_PROJECT_NAME=pet-tracker
POSTGRES_USER=pet_tracker
POSTGRES_PASSWORD=pet_tracker_dev   # or the password the stack was created with
POSTGRES_DB=pet_tracker
```

The SQL files in `priv/migrations/` are unchanged by the rename, so their
recorded checksums still match. Device tokens (`ptk_`), session tokens
(`pts_` and the `pt_session` cookie), and webhook secrets (`whsec_`) keep
their prefixes, so existing collars, sign-ins, and webhooks keep working.

## Unit tests

The `test` stage of the Dockerfile runs `mix format --check-formatted`,
`mix deps.unlock --check-unused` (no lock entry that nothing needs),
`mix compile --warnings-as-errors`,
`mix xref graph --format cycles --fail-above 0` (no dependency cycle
between source files), and `mix test --warnings-as-errors` (ExUnit). The build
fails if any step fails. CI also runs `mix hex.audit` as a step of its own:
it fails when Hex has retired a locked dependency or lists a security
advisory for it. The tests include the shared
protocol vectors in `../protocol/vectors/`
([`test/internet_of_dogs/protocol_vectors_test.exs`](test/internet_of_dogs/protocol_vectors_test.exs)),
so the build context is the **repository root**
(`backend/Dockerfile.dockerignore` trims it to the backend project and the
vectors). From the repository root:

```sh
docker build -f backend/Dockerfile --target test .
```

The unit tests need no database: `config/test.exs` starts neither the Repo,
nor the migrations, nor the delivery worker, nor the HTTP listener. To
iterate faster, mount the repository root into the Elixir image (so
`../protocol/vectors` resolves) and work in `backend/`:

```sh
# from the repository root; deps/ and _build/ land in backend/ (gitignored)
docker run --rm -v "$PWD":/repo -w /repo/backend \
  hexpm/elixir:1.20.5-erlang-28.5.0.10-alpine-3.25.1 \
  sh -c 'mix local.hex --force && mix local.rebar --force && mix deps.get && mix test'
```

With a local Elixir 1.20 / OTP 28 install, `mix deps.get && mix test` works
from `backend/` directly.

GitHub Actions (`.github/workflows/ci.yml`) runs this build on every pull
request and push to `main`. It also runs an end-to-end job that starts the
Compose stack with `DEV_AUTH_ENABLED=true` (the scripts sign in through
`POST /api/v1/auth/dev-session`), checks the migrated schema, checks that
unauthenticated dashboard requests get `401` and that the removed
`POST /api/v1/auth/register` and `POST /api/v1/auth/login` answer `404`, runs
the collar simulator with `--verify-ws` as a fixed owner account, checks that
a collar without a stored token gets `401` until its token is rotated, runs the multi-user community simulator with `--verify`
(see [Community map demo](#community-map-demo)), runs the community privacy
probe with `--verify` (see [Community privacy probe](#community-privacy-probe)),
runs `scripts/verify_deliveries.py` against a fake receiver and a fake Expo
Push API on the runner (with
`DELIVERY_RETRY_BASE_MS=150 DELIVERY_POLL_MS=100 DELIVERY_MAX_ATTEMPTS=3` and
`EXPO_PUSH_URL` pointing at the fake Expo Push API, see
[Delivery end-to-end check](#delivery-end-to-end-check)), runs
`scripts/verify_admin.py` with `ADMIN_EMAILS=ci-admin@example.com` (see
[Admin end-to-end check](#admin-end-to-end-check)) and
`scripts/verify_community_reports.py` (see
[Lost & Found end-to-end check](#lost--found-end-to-end-check)), and restarts the API. After
the restart it confirms that migrations are idempotent and unauthenticated
requests still get `401`, then signs in as that owner again (a development
session) and reads back the devices the simulator registered. It then
restarts the API with one more account in `ADMIN_EMAILS` (promoted at
startup, logged) and again without it (still an admin: never demoted
automatically). It also checks that `/api/v1/auth/demo-accounts` answers
`404` without `DEMO_MODE`, runs `scripts/verify_oauth.py` against its fake
OpenID provider with `DEV_AUTH_ENABLED=false` (so `dev-session` must answer
`404`) and again with `DEMO_MODE=true DEV_AUTH_ENABLED=true` (the demo login
and development session happy paths), and checks that `APP_ENV=production`
refuses to start without a Google or Apple provider, with an `http://`
`PUBLIC_BASE_URL`, or with `DEMO_MODE`, `DEV_AUTH_ENABLED` or an OIDC
endpoint override. The unit job fails if any file in `priv/static/` mentions
an HTML string sink (`innerHTML`, `outerHTML`, `insertAdjacentHTML`).

## Collar simulator

`scripts/simulate_collar.py` drives the whole collar protocol against a running
stack, using only the Python standard library. Its owners sign in through
`POST /api/v1/auth/dev-session`, so start the stack with
`DEV_AUTH_ENABLED=true` (the script fails with that hint when the route
answers `404`):

0. Owner accounts: unauthenticated or unknown-session requests to the
   dashboard endpoints (REST and WebSocket) get `401`. It signs in Owner A
   through a development session (a unique generated email unless
   `--owner-email` is given) and checks `/auth/me` with the bearer token and
   with the `pt_session` cookie, that the removed `POST`/`GET
   /api/v1/auth/register` and `/api/v1/auth/login` answer `404`, invalid
   development sessions (`400` for a bad email or display name, `403` for a
   cross-origin `Origin`), a second development session for the same email
   (any case, with a `role` in the body: the same owner, untouched, with a new
   session), a cross-origin cookie logout (`403`), and logout (`204`, only
   that session ends). It also signs in Owner B, another tenant, and checks
   that the collar's `ptk_` token is not accepted as an owner session.
1. Checks health and registers a device as Owner A (with a unique generated
   `hardware_id`, so repeated runs work), keeping the `device_token` that the
   API returns only once. A new device is `lost_only`, with no lost report.
2. Token authentication: no token → `401`, a wrong token → `403` (single and
   batch uploads), an unknown device → `404`.
3. Creates a 150 m safe zone, checks that Owner B does not see the new
   `lost_only` device, and opts it in with
   `PATCH /sharing {"map_visibility": "community"}` (still not on the map
   until its first fix).
4. Sends 8 GPS points (3 inside, 3 outside, 2 back inside) using
   `Authorization: Bearer`, a lowercase `bearer` scheme, and
   `X-Device-Token`. Asserts geofence status, the `exited_safe_zone` /
   `entered_safe_zone` alerts, and the config piggybacked on every response.
   Re-sending a point returns `409` with the config.
5. Remote configuration: invalid PATCHes (bounds, cross-field rules, wrong
   types, unknown fields, empty body) return `400` and change nothing; switching
   to `tracking_mode: "live"` bumps `config_version` (to `2` for a new device),
   and the next upload piggybacks the new config. Live alone leaves
   `is_lost: false` and changes nothing Owner B sees.
6. Lost report: invalid `POST /lost` bodies (`ttl_hours` 0, 169, or a
   string; an unknown field) get `400`, an unknown device `404`, and `GET`
   `405`. `POST /lost` without a body reports the pet lost for 24 h (the
   configuration is unchanged because it is already `live`); renewing with
   `{"ttl_hours": 48}` keeps `lost_since` and only moves `lost_expires_at`.
7. Battery: 19 % raises `low_battery`, a 22 % → 19 % wobble raises nothing
   (hysteresis), and 9 % raises `critical_battery`.
8. Batch upload: 2 new points plus 1 duplicate, out of order (`201`,
   `accepted: 2`, `duplicates: 1`, stored oldest first); the same batch again
   (`409`); a batch with one malformed point or no points (`400`, nothing
   stored).
9. Checks the latest position, history, and alert list (newest first).
10. Edits the safe zone (resize and rename, disable, enable) and acknowledges
    the low battery alert twice (idempotent).
11. Rotates the token: the old token gets `403`, the new one `201`.
12. Community handle: invalid `PATCH /api/v1/auth/me` bodies (blank, 41
    characters, not a string, unknown fields such as `display_name`, empty)
    get `400`, a cross-origin cookie request `403`, and no session `401`.
    Setting `"  Sim A  "` stores `"Sim A"`, and Owner B then sees
    `owner_handle: "Sim A"` on the same pin with the same `recorded_at`.
13. Sharing and found: invalid `PATCH /sharing` bodies get `400`. Switching
    to `lost_only` while lost keeps the same exact pin; `DELETE /lost`
    (found) clears the report, puts the collar back in `normal`, and removes
    the `lost_only` pet from Owner B's map (a second `DELETE` changes
    nothing). Back to `community`, the pet returns at its approximate anchor;
    `private` removes it, and a `POST /lost` while `private` switches the
    collar to `live` but publishes nothing.
14. Polygon safe zones, on a second (private) device it deletes at the end:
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
15. Favorites and ring requests: invalid `PATCH /favorite` bodies get `400`.
    With a newer second device (deleted afterwards), a favorite is listed
    first in `GET /api/v1/devices`, and the newer device is first again once
    the flag is cleared. `POST /ring` answers `202` and changes only
    `ring_requested_at`; again within the cooldown it gets `429` with
    `Retry-After`.

Around those steps it checks tenant isolation and the community map:

- After the walk, Owner B sees the pet in `GET /api/v1/community/pets` with
  only the public fields, `owner_handle: null` (no handle set yet), and
  `status: "community"`, at the static anchor of the newest fix's 150 m cell
  (within 150 m of the fix), with the `recorded_at` of the fix that entered
  that cell. Owner A does not see their own pet there. Box and circle
  filters match the published position exactly (no widening), never the
  real fix, and invalid filters get `400`.
- Once reported lost, Owner B sees the exact position with `is_lost: true`
  and `status: "lost"`, also with `?lost_only=true`.
- Owner B gets `404` on every endpoint of Owner A's device (REST, including
  `POST`/`DELETE /lost`, `PATCH /favorite`, `POST /ring`, and the device
  WebSocket), exactly as for an unknown device, never sees it in
  `GET /api/v1/devices`, and changes nothing.

It exits `0` when every check passes and `1` on the first failure.

```sh
DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_collar.py                  # 0.3 s between points
python3 scripts/simulate_collar.py --interval 0     # as fast as possible
python3 scripts/simulate_collar.py --interval 1     # slow enough to watch on the live map
python3 scripts/simulate_collar.py --interval 0 --verify-ws   # also verify WebSocket events
python3 scripts/simulate_collar.py --base-url http://localhost:8080 \
  --device-name Luna --hardware-id collar-001
# Use a fixed owner account (created by the first development session, reused afterwards):
python3 scripts/simulate_collar.py --owner-email me@example.com
# Drive a device created elsewhere (e.g. in the dashboard), as its owner:
python3 scripts/simulate_collar.py --device-id $DEVICE_ID --device-token ptk_... \
  --session-token pts_...
```

With `--device-id`, the simulator skips registration and token rotation, sends
its points after the device's latest one, and only checks what it created. The
device belongs to an owner, so pass that owner's `--session-token` (or their
`--owner-email`, which starts a development session for that account) and its
`--device-token`. A device without a token (`has_token: false`) cannot upload:
rotate its token first. The community map, lost report, community
handle, favorite, and ring steps only run for a device the simulator
registered itself, so a device created elsewhere keeps its sharing settings
and lost state.

`--verify-ws` adds WebSocket checks. The simulator uses a small RFC 6455
client built on the Python standard library. It:

1. Opens `/api/v1/ws` as Owner A and as Owner B before registering the
   device, and `/api/v1/devices/:id/ws` (as Owner A) right after.
2. Runs the scenario above.
3. Creates a short-lived decoy device (explicitly `community`), adds a zone
   and a point to it, then deletes both.
4. Asserts that `/api/v1/ws` received every event for the device in the
   predicted order: `device_created` (without the token), `safe_zone_created`,
   `device_updated` for every sharing change, lost report, favorite toggle,
   and accepted ring request, one `telemetry` event per stored point (single and batch uploads, each identical to the
   REST response minus `config`, plus `type`, including the zone and battery
   alerts), `config_updated` for the switch to `live` and each `live` ↔
   `normal` change made by the lost endpoints, three `safe_zone_updated`, and
   two `alert_acknowledged`. It must also have received all five of the
   decoy's events, and no event may contain a device token.
5. Asserts that the device-scoped socket received this device's events and none
   of the decoy's. A final `ping` → `pong` round trip marks the end of its
   stream.
6. Asserts that Owner B's `/api/v1/ws` received only `community_pet_updated`
   and `community_pet_removed` frames with public fields, exactly as
   predicted: one update per change of the published state (a new cell while
   approximate, every upload while lost, a visibility or lost change, a new
   handle), none for uploads that stay in the same cell, none for the `live`
   toggle or for a renewal, and one static anchor per cell. For the decoy it
   must have received one update and one removal, and none of Owner A's
   private events.

In step 14 it also opens the polygon device's own socket and asserts that it
received exactly that device's events, in order and identical to the REST
responses: `device_updated`, every `safe_zone_created` / `safe_zone_updated`
(carrying the `shape` and the closed `vertices` ring), `telemetry` and
`safe_zone_deleted`.

## Live map

Open <http://localhost:8080/app>. Without a session the page shows the public
[Community Lost & Found](#community-lost--found) and a **Sign in** button.
That opens the sign-in screen, with **Continue with Google** and **Continue
with Apple** (the providers configured on the server; the first sign-in
creates the account), plus one-click demo accounts with `DEMO_MODE=true`.
Either way the server sets the HttpOnly `pt_session` cookie; the page never
sees the session token. A failed Google or Apple sign-in comes back as
`?auth_error=<code>`, shown as a fixed message and removed from the address
bar. There are no passwords: `POST /api/v1/auth/register` and
`POST /api/v1/auth/login` no longer exist (`404`), and scripts sign in with
`POST /api/v1/auth/dev-session` when the API runs with `DEV_AUTH_ENABLED=true`
(see [Development sessions](#development-sessions-dev_auth_enabledtrue-only)).
To watch a pet move, add a device and run the command its token dialog shows
(it passes your session as `--session-token "$INTERNET_OF_DOGS_SESSION"`), or let
the collar simulator use an owner of its own (with `DEV_AUTH_ENABLED=true`):

```sh
python3 scripts/simulate_collar.py --interval 1 --owner-email me@example.com
```

The page is served by the Phoenix application itself from `priv/static/`
(`index.html`, `styles.css`, and the ES modules `app.js`, `auth.js`,
`community.js`, `lost-found.js`, `report-form.js`, `api.js`, ...; the admin console's `admin.html`, `admin.css`,
`admin.js` and `admin-api.js` live there too). It loads Leaflet 1.9.4 from unpkg (pinned with
SRI hashes) and standard OpenStreetMap raster tiles, so the browser needs
internet access.

- **Account bar:** the signed-in owner's display name (shown only to them),
  an optional **Community handle** setting (saved with
  `PATCH /api/v1/auth/me`; leave it blank to show other owners only your
  pets' names), and **Sign out**. With `DEMO_MODE=true` it also has a
  **Switch user** picker listing the `@demo.local` accounts. A platform
  admin also gets an **Admin** link to the admin console (`/admin`, see
  [Platform admin](#platform-admin)); it is hidden for every other owner.
- **Lost & Found:** the public view, also for signed-in owners. It has a map of
  its own, so nothing private is ever drawn on it. The list and the map show
  lost dogs, found dogs and pets reported lost with a collar, each with its own
  pin and filter chip. Opening one shows its photos, details, contact, comments,
  sightings (pins on the map) and links between a found and a lost report, with
  forms to add each, **Flag**, **Copy link** and, for whoever posted it, **Mark
  Reunited**. **I found a lost dog** and **My dog is lost** open the report
  form: a pin (click the map, **Use current location** or **Use map center**),
  what the dog looks like, up to three photos (redrawn and shrunk in the
  browser) and contact details, under a notice that all of it is public. An
  owner who clicks **My dog is lost** first picks a pet, which is reported lost
  like **Report Lost** does and can then get photos and a description, or
  another dog. A visitor gets a one-time **Manage / Mark Reunited** link, also
  kept in that browser's `localStorage`. Links into it: `/app?view=community`,
  `/app?action=found`, `/app?action=lost`, `/app?report=<id>` and
  `/app?report=<id>&token=<token>` (the token leaves the address bar at once).
- **Connection indicator:** shows `Live`, `Reconnecting...` (exponential
  backoff from 0.5 s up to 10 s), `Offline` (browser offline) or `Signed out`.
- **Devices panel:** a card per device with a status badge (`Inside`,
  `Outside`, or `No fix`), battery, distance to the nearest safe zone (from a
  circle's center; for a polygon, `Inside` or the distance outside its
  boundary), and time of the last fix; `Private` and `Lost only` pets carry a chip. Click
  a card to select the device and zoom to it. `Follow` (on by default) keeps
  the selected device centered as fixes arrive; dragging the map turns it off.
- **Inspector** (selected device): tracking mode (`Eco`, `Normal`, `Live`;
  **Live** is private high-frequency tracking and never reports the pet lost
  or shares it), intervals, a separate **Lost pet** control, **Community map
  sharing** (`Community`, `Lost only`, `Private`, plus **Approximate location
  (~150 m)**, which only applies to `Community`; saved with
  `PATCH /api/v1/devices/:id/sharing`), safe zones (`150 m radius` or
  `Polygon · 5 vertices`), token rotation, and deletion. **Report Lost** asks
  for confirmation (explaining that anyone will see the exact location on the
  public Lost & Found map for 24 hours, or that a `Private` pet stays hidden, and that the collar
  switches to Live) and then calls `POST /api/v1/devices/:id/lost`; while the
  report is active the control shows its expiry and **Mark as Found**
  (`DELETE .../lost`), and after it expires it offers **Report Lost again**.
  Sharing and lost changes made in another tab arrive as `device_updated` and
  update the controls live.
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
  pin; a pet its owner reported lost is a pulsing red pin at its exact
  position, above your own markers, and its arrival raises a "Lost pet
  alert" toast (and a desktop notification when alerts are on). Popups are
  read-only: name, the owner's community handle (omitted when the owner set
  none, so the pet is shown by name only), status, and "Updated ... ago",
  with a **Center** button. The map toolbar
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
the session ended: the page returns to the public Lost & Found, with the
sign-in screen over it, instead of reconnecting forever.

On every (re)connect the page loads a full snapshot over REST: devices, safe
zones, the last 6 hours of history (at most 5000 points), recent alerts, and
up to 200 community pets. After that, WebSocket events keep it current. Events
that arrive while the snapshot loads are buffered and replayed. Every API
string is rendered with `textContent` or passed to Leaflet as a DOM node,
never as HTML. A Content Security Policy restricts scripts, styles, and images
to this server, unpkg, and the OpenStreetMap tile server.

### Community map demo

`scripts/simulate_community.py` seeds five demo owners in Buenos Aires, two
pets each, and keeps every collar reporting (standard library only). It
creates and signs in to the demo accounts through
`POST /api/v1/auth/dev-session`, so the API needs `DEV_AUTH_ENABLED=true` as
well as `DEMO_MODE=true` (both local only; production refuses them):

```sh
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py            # one tick every 2 s until Ctrl+C
```

| Login | Name | Community handle | Pets |
| --- | --- | --- | --- |
| `sofia@demo.local` | Sofía | `Sofi` | Luna (community, ~150 m), Milo (private) |
| `mateo@demo.local` | Mateo | none | Rocky (community, exact), Nina (community, ~150 m) |
| `valentina@demo.local` | Valentina | `Vale` | Coco (community, ~150 m; gets lost), Lola (lost only) |
| `lucas@demo.local` | Lucas | none | Max (community, exact), Toby (community, ~150 m) |
| `camila@demo.local` | Camila | `Cami` | Kira (community, ~150 m; naps in one cell), Simón (private) |

Every pet is created with an explicit `map_visibility` (the API default is
`lost_only`). Other owners see the pets of owners without a handle by pet
name only.

Demo accounts have no password. Open <http://localhost:8080/app>: with
`DEMO_MODE=true` the sign-in screen lists the demo accounts (one click is a
passwordless `POST /api/v1/auth/demo-login`) and the account bar can switch
between them. Without `DEMO_MODE` the web pages only offer Google and Apple
sign-in.

`--with-admin` also seeds a platform admin for the [admin console](#admin-console-admin),
`admin@demo.local` ("Platform Admin", no pets). The role
comes only from `ADMIN_EMAILS` (see [Admin accounts](#admin-accounts-admin_emails)),
so start the stack with that email listed:

```sh
DEMO_MODE=true DEV_AUTH_ENABLED=true ADMIN_EMAILS=admin@demo.local \
  docker compose up --build -d --wait
python3 scripts/simulate_community.py --with-admin
```

Then open <http://localhost:8080/admin>; with `DEMO_MODE=true` its sign-in
screen offers the demo admin as a one-click login, and the live map lists it
first among the demo accounts, with an **Admin** badge instead of a pet
count. If the API does not list the email, the account stays a regular owner
and the simulator prints a warning (with `--verify`, it fails). Restarting
the API with the email listed promotes the existing account.

Setup is idempotent: each owner gets a development session (the first run
creates the account) and the community handle above (set or cleared with `PATCH /api/v1/auth/me`),
existing `demo-*` collars are reused with a freshly rotated token, the
sharing settings and one safe zone per pet are enforced, any lost report
left by an earlier run is cleared, and every pet starts in `normal` tracking
mode. Coco is reported lost with `POST /api/v1/devices/:id/lost` (which also
switches its collar to `live`) at tick 5 (`--lost-at`), wanders out of its
safe zone, and is marked found with `DELETE .../lost` (back to `normal`) at
tick 15 (`--found-at`); the story repeats every 30 ticks (`--cycle`), and
Lola (lost only) is also reported lost at ticks 20 to 25 of each cycle,
appearing on other owners' maps only then. Any pet still reported lost is
marked found on exit (Ctrl+C included).

`--verify` runs `--found-at` + 2 ticks (17 by default) without delay and
checks, as every owner: each sees exactly their own two devices; the
community list holds other owners' `community` pets (and `lost_only` pets
only while reported lost) but never their own or `private` ones, with
`owner_handle` set to the owner's handle or `null`; approximate pets sit at
a static anchor of the real fix's 150 m cell (within 160 m of it) with
`approximate_radius_m: 150`, exact pets at the real fix, and `recorded_at`
is that of the fix that last changed what the map shows; once Coco is
reported lost it is exact with `is_lost: true` and `status: "lost"`, and
`?lost_only=true` lists only Coco among the demo pets; once found it is
approximate again; and no community pet carries a private field. Sofía's
`/api/v1/ws` must receive exactly one community frame per change of a pet's
published state (no duplicates, none for Kira while it naps in one cell)
and no other owner's private events. It also checks
`/api/v1/auth/demo-accounts` (listed with 2 pets each in demo mode, and
with `--with-admin` the admin with `role: "admin"` and no pets; `404`
otherwise). It exits 0 on success and 1 on the first failure:

```sh
python3 scripts/simulate_community.py --interval 0 --verify
```

### Community privacy probe

`scripts/privacy_probe.py` attacks the community map the way a scraper
would (standard library only, reusing the WebSocket client and grid helpers
of `simulate_collar.py`). It creates a victim V, a Sybil S, and an
attacker A through `POST /api/v1/auth/dev-session`; A owns no pets and only reads `GET /api/v1/community/pets` and
its own `/api/v1/ws`. Each probe runs at a random remote site (printed with
its `--seed`) so other pets never fall inside a probe area. The probes
cover the P0 parts of the adversarial verification matrix in
[../research/location-privacy.md](../research/location-privacy.md#52-adversarial-verification-matrix):

| Probe | Checks |
| --- | --- |
| T1a | `LIMIT` oracle, noninterference: with S's dummy pets placed around V's approximate pet, a fixed suite of queries (anywhere, boxes, circles; `limit` 1, 2, default, 500; `lost_only` true and false) returns byte-identical bodies before and after V moves about 80 m inside the same cell, and A receives no frame. A fix in the next cell must change the answers (positive control). |
| T1b | The active binary-search attack (bounding box with `limit=1`, then circle radii around three centres, trilaterated) converges to V's published anchor, never to the real fix, and its full transcript is identical for both real fixes. |
| T5 | Live decoupling: `tracking_mode: "live"` without `POST /lost` sends A nothing and changes nothing A sees (a `community` pet stays approximate, a `lost_only` pet stays hidden, even after uploading). `POST /lost` shows the `lost_only` pet (one exact frame) and `DELETE /lost` removes it (one removal frame). |
| T6 | Default visibility: a device created without `map_visibility` is `lost_only` with `approximate_location: true`, and stays invisible to A (REST and WebSocket) after uploading fixes. |
| T7 | No duplicate frames: five fixes spread inside one cell plus a batch of three more produce exactly one `community_pet_updated`, keeping the first fix's `recorded_at`; a fix in the next cell produces exactly one more. |
| T8 | The serving cell stays private: uploads with a marker `cell` leave no cell key or marker value in any upload response, community response (pets and reports), WebSocket frame (the owner's own included) or other device endpoint, also while the pet is lost. Only the owner reads them back, from `/cells`. |

Throughout, every community pet A receives must carry only the public
fields, no response may contain V's or S's email or display name, and A must
never receive a private event. Run it against a quiescent stack, as CI does,
because the "anywhere" probes cover the whole map:

```sh
DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/privacy_probe.py --verify             # exit 1 if any probe fails
python3 scripts/privacy_probe.py --seed 42 --verify   # repeat a run's probe sites
```

Without `--verify` it prints the same report and always exits 0 (useful to
watch the attack against another build). `--base-url` selects another stack.

## Platform admin

Platform admins are owner accounts with `role: "admin"`. They sign in like
every owner and keep their own pets and live map. They also get fleet-wide
observability and five audited support actions: the console at `/admin`
and the JSON API under `/api/v1/admin/*` that it calls. Being an admin adds
no visibility on the owner routes: `/api/v1/devices`, the community map and
`/api/v1/ws` behave exactly as for any other owner.

### Admin accounts (`ADMIN_EMAILS`)

There is no public way to become an admin (no sign-in reads a role from the
request; a `role` key in a development session body is ignored). An account
is an admin only when:

- it is created (its first Google or Apple sign-in, or its first development
  session) with an email listed in `ADMIN_EMAILS`;
- it already exists when the API starts with its email listed: right after
  the migrations, before the HTTP listener starts, the API promotes the
  listed accounts and logs `Promoted N admin account(s) from ADMIN_EMAILS`
  (a failed promotion is logged and leaves them owners); or
- another admin promotes it (`PATCH /api/v1/admin/owners/:id/role`).

Removing an email from `ADMIN_EMAILS` never demotes anyone; it only stops
future promotions, so demote admins from the console or the API. Demoting
the last admin is refused (`409 {"error": "Cannot remove the last admin
account"}`), and two admins demoting each other at the same time leave
exactly one, so a platform that has an admin always keeps one.

```sh
ADMIN_EMAILS=ops@example.com docker compose up --build -d --wait
```

### Admin console (`/admin`)

Open <http://localhost:8080/admin>. The page is public static HTML served
like the live map (`priv/static/admin.html` with `admin.css`, `admin.js` and
`admin-api.js`; the same Content Security Policy and SRI-pinned Leaflet
1.9.4). All of its data comes from `/api/v1/admin/*`, sent with the
browser's `pt_session` cookie. Signed out, it shows **Continue with Google**
and **Continue with Apple** (coming back to `/admin`) and, with
`DEMO_MODE=true`, one-click buttons for the `@demo.local` admins. The member
drawer lists how each member signs in (**Sign-in providers**: Google and
Apple identities, with the provider's email when it differs, such as an
Apple Private Relay address). An
owner who is not an admin gets a "403 — Platform admin access required"
card with a link back to the live map. An admin sees:

- **Top bar:** connection state and the time of the last update,
  **Auto-refresh** (every 15 s while the tab is visible; on by default),
  **Refresh**, a link to the live map, the admin's name and email, and
  **Sign out**.
- **KPIs** from `GET /api/v1/admin/overview`: members (and admins), online
  collars, stale and offline collars, lost pets, unacknowledged alerts, and
  failed (dead-lettered) deliveries. **Lost pets** and **Failed
  deliveries** open the matching filtered list.
- **Fleet Map:** the last position of up to 1000 collars, colored by
  operational status, with lost pets on top inside a pulsing halo; filter
  chips with counts (All, Lost only, Online, Stale, Offline, Low/critical
  battery) and **Fit all**. Clicking a marker opens the collar.
- **Members:** search (email, display name, community handle) and role
  filter; pets, active sessions, unacknowledged alerts, last fix, and
  registration date per member.
- **Pets & Collars:** search (pet name, hardware id, owner email or name),
  status, battery and lost filters; lost pets first.
- **Cell towers:** the cells collars reported with their uploads, grouped by
  identity: totals, a coverage map and a table, with a search (cell id, TAC,
  MCC-MNC, PCI, EARFCN) and a radio filter that apply to all three. The map
  draws up to 1000 cells, colored by average RSRP: strong from -95 dBm, fair
  down to -110 dBm, weak below. A circle covers the fixes collars had while
  on the cell (radius at least 150 m): it shows where the cell was heard, not
  where its antenna is.
- **Deliveries:** dead letters by default, with status and channel filters
  and a **Retry** button on each dead letter.
- **Audit Log:** every support action, newest first, in words (for example
  `ana@example.com: owner → admin`), filterable by action; owner and collar
  targets open their details.
- **Community reports:** the public lost and found reports with their photos,
  contact details and poster, the most flagged first, with status and **Flagged
  only** filters, **View** (the public page) and **Remove report**.

Clicking a row opens a side panel (closed with Esc, the backdrop, or its
close button) with the details and actions. For a member: their pets, their
sessions, webhooks and push subscriptions (counts), **Promote to admin** or
**Demote to owner**, and **Revoke all sessions**. For a collar: the owner (**Open
member**), last position (**Show on fleet map**), latest telemetry,
configuration, safe zones, recent alerts and deliveries (each dead letter
with **Retry**), and **Clear lost report** while it is lost. For a cell: its
identity and radio channel, signal statistics, estimated coverage (**Copy
coordinates**, **Show on map**), the collars seen on it (each opens on top,
with a Back button) and its recent observations. Every action
asks for confirmation, with an extra warning when it targets your own
account (demoting yourself leaves the console; revoking your own sessions
signs you out), and reports the result in a toast; refusals such as the
last-admin `409` are also shown next to the action. Lists are paged 25 rows
at a time. As on the live map, every API string is rendered with
`textContent` or as a DOM node, never as HTML; a `401` from any request
returns to the sign-in screen and a `403` to the access-required card.

### Admin API

| Method | Path | Success | Errors |
| --- | --- | --- | --- |
| `GET` | `/api/v1/admin/overview` | 200: platform totals | 401, 403 |
| `GET` | `/api/v1/admin/owners?q=&role=&limit=&offset=` | 200 (`owners`, `total`, `limit`, `offset`), newest first | 400 (invalid parameter), 401, 403 |
| `GET` | `/api/v1/admin/owners/:id` | 200: the owner with session, webhook and push counts, linked sign-in `identities` (`provider`, `email`, `email_verified`, `created_at`; never the provider's subject) and their `devices` | 400 (malformed UUID), 401, 403, 404 |
| `PATCH` | `/api/v1/admin/owners/:id/role` | 200 (`owner`), body `{"role": "owner" \| "admin"}` | 400, 401, 403, 404, 409 (last admin), 415 |
| `POST` | `/api/v1/admin/owners/:id/revoke-sessions` | 200 (`owner_id`, `revoked_sessions`) | 400, 401, 403, 404 |
| `GET` | `/api/v1/admin/devices?q=&owner_id=&status=&battery_tier=&lost_only=&limit=&offset=` | 200 (`devices`, `total`, `limit`, `offset`), lost pets first, then by last fix | 400, 401, 403 |
| `GET` | `/api/v1/admin/devices/:id` | 200: the device with `has_token`, `config`, `latest_telemetry`, `safe_zones`, and the 20 most recent alerts and deliveries | 400, 401, 403, 404 |
| `GET` | `/api/v1/admin/devices/:id/cells?from=&to=&limit=` | 200 (`device_id`, `count`, `observations`), newest first (see [Cell observations](#cell-observations)) | 400, 401, 403, 404 |
| `DELETE` | `/api/v1/admin/devices/:id/lost` | 200 (`device`, `changed`) | 400, 401, 403, 404 |
| `GET` | `/api/v1/admin/cells?q=&rat=&device_id=&limit=&offset=` | 200 (`summary`, `cells`, `total`, `limit`, `offset`), most recently seen first | 400, 401, 403 |
| `GET` | `/api/v1/admin/cells/:rat/:mcc/:mnc/:tac/:cell_id?limit=` | 200 (`cell`, `devices`, `observations`: the newest `limit`) | 400, 401, 403, 404 |
| `GET` | `/api/v1/admin/deliveries?status=&channel=&limit=&offset=` | 200 (`deliveries`, `total`, `limit`, `offset`), newest first | 400, 401, 403 |
| `POST` | `/api/v1/admin/deliveries/:id/retry` | 200 (`delivery`) | 400, 401, 403, 404, 409 (not `dead_letter`) |
| `GET` | `/api/v1/admin/community-reports?status=&flagged_only=&limit=&offset=` | 200 (`reports`, `total`, `limit`, `offset`), most flagged first, then newest; `status` is `active`, `reunited`, `expired` or `removed` | 400, 401, 403 |
| `POST` | `/api/v1/admin/community-reports/:id/remove` | 200 (`report`, `changed`: `false` when it was already removed) | 400, 401, 403, 404 |
| `GET` | `/api/v1/admin/audit-logs?action=&limit=&offset=` | 200 (`audit_logs`, `total`, `limit`, `offset`), newest first | 400, 401, 403 |

```sh
curl -H "Authorization: Bearer $ADMIN_TOKEN" http://localhost:8080/api/v1/admin/overview
# 200 {"generated_at": "...", "owners_total": 8, "admins_total": 1,
#      "active_sessions_total": 9, "devices_total": 11,
#      "devices_by_status": {"online": 10, "stale": 0, "offline": 0, "never_seen": 1},
#      "devices_lost_total": 1,
#      "devices_by_battery_tier": {"normal": 11, "low": 0, "critical": 0},
#      "alerts_unacknowledged_total": 14, "deliveries_pending_total": 0,
#      "deliveries_dead_letter_total": 0}

curl -H "Authorization: Bearer $ADMIN_TOKEN" \
  'http://localhost:8080/api/v1/admin/devices?status=offline&battery_tier=critical&limit=10'
# 200 {"devices": [{"id": "...", "name": "Rex", "hardware_id": "...",
#      "owner": {"id": "...", "email": "...", "display_name": "..."},
#      "operational_status": "offline", "tracking_mode": "normal",
#      "battery_tier": "critical", "map_visibility": "community",
#      "approximate_location": true, "is_lost": false, ...,
#      "last_location": {"latitude": ..., "longitude": ..., "recorded_at": "..."}, ...}],
#      "total": 1, "limit": 10, "offset": 0}

curl -X PATCH -H "Authorization: Bearer $ADMIN_TOKEN" -H 'Content-Type: application/json' \
  -d '{"role": "admin"}' http://localhost:8080/api/v1/admin/owners/$OWNER_ID/role
# 200 {"owner": {"id": "...", "email": "...", ..., "role": "admin", "created_at": "..."}}
```

- **Access.** Every route checks the caller before anything else, path ids
  included: `401 {"error": "Authentication required"}` without an owner
  session (collar `ptk_` tokens are refused), `403 {"error": "Admin access
  required"}` for an owner who is not an admin, and, for cookie-authenticated
  writes from another origin, the usual `403 {"error": "Cross-origin request
  rejected"}`. The role is read with the session on every request, so a
  demotion takes effect at once. Other methods get `405` with the path's
  `allow` header, and unknown `/api/v1/admin/*` paths `404`.
- **No caching.** Every response, errors, `404` and `405` included, carries
  `cache-control: no-store`: these responses hold other people's emails and
  exact collar positions. No response ever carries a password hash, a
  session or collar token (or its digest), a webhook secret, or a push key.
- **Listings** take `limit` (1 to 200, default 50) and `offset` (0 to
  1 000 000). `q` is a case-insensitive substring (at most 100 characters;
  `%` and `_` match literally). `role` is `owner` or `admin`; `status`
  (devices) is `online`, `stale`, `offline` or `never_seen`; `battery_tier`
  is `normal`, `low` or `critical`; `lost_only` is `true` or `false`;
  delivery `status` is `pending`, `delivered` or `dead_letter`, and
  `channel` is `web_push` or `webhook`; `rat` is `lte_cat_m`, `nb_iot`, `lte`
  or `gsm`; `action` is one of the audit actions
  below. Any other value is `400` with the reason, for example
  `{"error": "status must be one of: online, stale, offline, never_seen"}`.
- **Owners** carry `role`, `device_count`, `active_session_count`,
  `lost_device_count`, `unacknowledged_alerts_count`, and `last_seen_at`
  (the newest fix of any of their devices).
- **Devices** carry their owner, `operational_status` (below),
  `tracking_mode`, `battery_tier`, sharing settings, the lost report,
  `last_location`, and counts of active safe zones, unacknowledged alerts and
  dead-lettered deliveries. `is_lost` (and the `lost_only` filter, the lost
  totals and the ordering) only counts reports that have not expired.
- **Cells** group every collar's [cell observations](#cell-observations) by
  `(rat, mcc, mnc, tac, cell_id)`. Each carries `pcis`, `earfcns`, the LTE
  `band` of the newest EARFCN, `enodeb_id` and `sector_id` (all three `null`
  for GSM), `{min, avg, max}` of RSRP, RSRQ, RSSI and SINR, and how many
  observations, devices and observations with neighbors it has. An
  observation is located by the fix it was stored with: `gnss_samples` counts
  them, `centroid_lat`/`centroid_lng` is their mean weighted by
  `max(1, rsrp + 160)` (an unreported RSRP counts as -110 dBm), and
  `spread_radius_m` the distance to the farthest; all `null` without a fix.
  The filters select observations, so with one a cell's figures cover only
  the matching ones. `summary` covers every match, not only the page.
- **Deliveries** carry the owner's email and display name, the device, and
  the alert's type and message on top of the owner's own
  [delivery](#deliveries) fields.
- **Clearing a lost report** follows the rules of the owner's own
  `DELETE /api/v1/devices/:id/lost`: a pet still in `live` cadence goes back
  to `normal`, the owner's live feed gets `device_updated` (and
  `config_updated`), and other owners' community maps update. `changed` is
  `false` (and nothing is audited) when the pet was not lost.
- **Retrying a delivery** requeues a `dead_letter` delivery as `pending`,
  due now, with its attempts, error and status code reset, and wakes the
  delivery worker. It keeps its idempotency key (the alert id), so a
  receiver that did get an earlier attempt can drop the duplicate.
- **Setting the current role again** succeeds without an audit entry.
  Revoking sessions deletes every session of the owner (expired ones
  included), so all their tokens stop working at once.

The `operational_status` of a collar compares the age of its last fix with
how often it is expected to report (`effective_s`: `live_interval_s` in
`live` mode, `eco_interval_s` in `eco` mode, and the larger of
`normal_interval_s` and `stationary_max_interval_s` in `normal` mode, since
a resting collar backs off between wakes):

| Status | Last fix |
| --- | --- |
| `never_seen` | none yet |
| `online` | at most `max(2 × effective_s, 10 min)` old |
| `stale` | at most `max(6 × effective_s, 1 h)` old |
| `offline` | older |

### Audit log

Every support action that changes something writes one row to
`admin_audit_logs`, in the same transaction as the change: the acting admin
(`actor_owner_id`, and `actor_email`, copied so the entry stays readable if
that account is deleted), the action, its target, and action-specific
`metadata` that never holds a secret. `GET /api/v1/admin/audit-logs` lists
them newest first, with `metadata` keys sorted.

| `action` | `target_type` | `metadata` |
| --- | --- | --- |
| `owner_role_changed` | `owner` | `previous_role`, `new_role`, `target_email` |
| `owner_sessions_revoked` | `owner` | `revoked_sessions`, `target_email` |
| `device_lost_cleared` | `device` | `device_name`, `owner_id`, `was_lost`, `was_effectively_lost`, `lost_expires_at`, `tracking_mode_reverted` |
| `delivery_retried` | `delivery` | `alert_id`, `channel`, `owner_id`, `previous_attempts` |
| `community_report_removed` | `community_report` | `kind`, `previous_status`, `pet_name`, `flag_count`, `owner_id` |

Reads are not audited, and neither are actions that change nothing
(setting the current role, clearing a pet that is not lost).

### Admin end-to-end check

`scripts/verify_admin.py` (standard library only, reusing
`simulate_collar.py` and the fake receiver of `verify_deliveries.py`)
checks the whole admin surface against a running stack: access control
(`401`, `403`, cross-origin `403`, `405`, `no-store`) on every route, the
`ADMIN_EMAILS` account-creation bootstrap (a `role` in the development
session body is ignored), the console page (`GET` and `HEAD
/admin` as `text/html; charset=utf-8` with its Content Security Policy and
`/static/admin.js`, other methods `405`, and its assets), fleet reads
against fixtures in every status (totals, filters, search, paging,
lost-first order, no secrets), cells grouped from made-up observations
(band, statistics, centroid and spread recomputed), the last-admin guard (including two admins
demoting each other at once), role changes, session revocation, clearing a
lost report (live feed and community map), retrying a dead letter through
the fake receiver (delivered exactly once), and the audit trail of all of
it. `--admin-email` must be in `ADMIN_EMAILS` and be the only admin when it
starts; short delivery settings make the dead letter appear within
seconds:

```sh
DEV_AUTH_ENABLED=true ADMIN_EMAILS=ci-admin@example.com DELIVERY_RETRY_BASE_MS=150 \
  DELIVERY_POLL_MS=100 DELIVERY_MAX_ATTEMPTS=3 docker compose up --build -d --wait
python3 scripts/verify_admin.py --base-url http://localhost:8080 \
  --admin-email ci-admin@example.com --receiver-host host.docker.internal
```

Use `--receiver-host 127.0.0.1` for an API running directly on this machine.
It exits 0 when every check passes and 1 on the first failure.

## WebSockets

| Endpoint | Receives |
| --- | --- |
| `ws://localhost:8080/api/v1/ws` | Every event about the owner's devices, plus community events about other owners' pets |
| `ws://localhost:8080/api/v1/devices/:id/ws` | Only events about device `:id`, which must belong to the owner |
| `ws://localhost:8080/api/v1/community/ws` | Public [Lost & Found](#community-lost--found) reports; no session |

The first two require an owner session, checked before the upgrade, exactly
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
| `config_updated` | `PATCH /api/v1/devices/:id/config`, or `POST`/`DELETE /api/v1/devices/:id/lost` when they switch `tracking_mode` | `{"type": "config_updated", "config": <device config>}` |
| `telemetry` | Each point stored by `POST /api/v1/telemetry` or `POST /api/v1/telemetry/batch` | `{"type": "telemetry", "telemetry": {...}, "geofence_status": [...], "alerts_triggered": [...]}` |
| `alert_acknowledged` | `POST /api/v1/devices/:id/alerts/:alert_id/ack` | `{"type": "alert_acknowledged", "device_id": "<uuid>", "alert": <alert>}` |
| `device_updated` | `PATCH /api/v1/devices/:id/sharing` (always), `POST`/`DELETE /api/v1/devices/:id/lost` (when the device changed), `PATCH /api/v1/devices/:id/favorite` (always), `POST /api/v1/devices/:id/ring` (when accepted) | `{"type": "device_updated", "device": <device>}` |
| `community_pet_updated` | What other owners see of another owner's pet changed (`/api/v1/ws` only): it appeared (shared, or reported lost), its approximate position moved to a new cell, its exact position moved (lost, or `approximate_location: false`), it was reported lost or found, its accuracy setting changed, or its owner's community handle changed. Never for `tracking_mode` changes, a renewed lost report, or fixes that leave the published state unchanged | `{"type": "community_pet_updated", "pet": <community pet>}` |
| `community_pet_removed` | Another owner's pet left the community map: made private, `lost_only` and marked found (or its expired report noticed at its next fix), or deleted (`/api/v1/ws` only) | `{"type": "community_pet_removed", "pet_id": "<uuid>"}` |

`<device>`, `<safe zone>`, `<device config>`, `<alert>`, and
`<community pet>` have the same shape as the REST responses. Only the owner
receives the events about their devices. Other owners receive only the two
`community_pet_*` events, and only while the pet is visible to them (or
leaving the map); an owner never receives community events about their own
pets. Community events are sent only when the stored public projection
changes (see [Sharing and the community map](#sharing-and-the-community-map)),
so, while a pet is not lost, their timing does not reveal how often its
collar wakes up.
`device_created` never carries the device token, and token rotation is not
broadcast at all.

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

The public endpoint carries only these events, and no event about a collar,
an owner or a contact:

| `type` | Payload |
| --- | --- |
| `community_report_created`, `community_report_updated` | `report`, as in the list of reports |
| `community_report_resolved` | `report_id`, `status` (`reunited` or `removed`) |
| `community_report_update_added` | `report_id`, `update` |

A public socket is closed after 120 s without a frame from the client, so
clients should send `ping` more often than that.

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

**How it works:** `InternetOfDogs.Events`
([`lib/internet_of_dogs/events.ex`](lib/internet_of_dogs/events.ex)) publishes over
`Phoenix.PubSub` (the server `InternetOfDogs.PubSub`, started by the application
supervisor before the HTTP endpoint). Every event carries the id of the
owner whose device it is about; the owner id is never part of the JSON
frames. Private events go to the topics `owner:<owner id>` and
`owner:<owner id>:device:<device id>`, community events to `community`.
Each WebSocket process (`InternetOfDogsWeb.LiveSocket`) subscribes itself with a
filter: the owner's feed (the owner's devices, plus other owners' community
events) or a single device of the owner. Topics only narrow the broadcast:
every subscription registers its filter with `InternetOfDogs.Events` as its
`Phoenix.PubSub.Sender`, which checks it before delivering, so the
`community` topic never shows an owner their own pets. `Phoenix.PubSub`
drops the subscriptions of a process that exits for any reason (even
`kill`), so dead subscribers never accumulate. Each WebSocket also monitors
the PubSub server. If it crashes, the supervisor restarts it with no
subscriptions, and open sockets close so clients reconnect and subscribe
again. HTTP handlers keep working while it restarts; events published in
that window are dropped with a warning.

## API reference

All API responses are JSON (only `/`, `/app`, `/admin` and `/static/*` serve other content).
Errors always use the shape `{"error": "message"}`.
Timestamps are RFC 3339 strings and are returned in UTC.

| Method | Path | Success | Errors |
| --- | --- | --- | --- |
| `GET` | `/` | 302 to `/app` (in production the reverse proxy serves the website at `/` instead) | |
| `GET` | `/app` | 200 (web app HTML: My Pets, the live map and alerts; its data needs an owner session) | |
| `GET` | `/admin` | 200 (admin console HTML; its data needs an admin session) | |
| `GET` | `/static/*` | 200 | 404 |
| `GET` | `/health` | 200 | 503 if the database is unreachable |
| `GET` | `/api/v1/auth/providers` | 200 (`providers`, `demo_mode`, `dev_auth_enabled`) | |
| `GET` | `/api/v1/auth/oauth/:provider/start?return_to=/app\|/admin\|mobile` | 302 to Google or Apple (`provider` is `google` or `apple`); `return_to=mobile` also takes `code_challenge` and `code_challenge_method=S256` | 400 (other `return_to`, or an invalid `code_challenge`), 404 (provider not configured), 429 |
| `GET` | `/api/v1/auth/oauth/google/callback` | 302 to `return_to` with the `pt_session` cookie, or with `?auth_error=<code>`; for `return_to=mobile`, 302 to `internetofdogs://auth/callback?code=<code>` (no cookie) or `?auth_error=<code>` | 404 (Google not configured), 429 |
| `POST` | `/api/v1/auth/oauth/apple/callback` | 303 to `return_to` with the `pt_session` cookie, or with `?auth_error=<code>` (Apple's `form_post`); for `return_to=mobile`, 303 to the app as for Google | 404 (Apple not configured), 413, 429 |
| `POST` | `/api/v1/auth/oauth/mobile-exchange` | 200 (`owner`, `session_token`; no cookie), body `{"code": "ptm_...", "code_verifier": "..."}` (`code_verifier` required when the sign-in had a `code_challenge`) | 400, 401 (unknown, expired or used code, or a missing or wrong `code_verifier`), 413, 415, 429 |
| `POST` | `/api/v1/auth/dev-session` | 200 (`owner`, `session_token`, cookie), body `{"email": "...", "display_name": "..."}` (`display_name` optional), only with `DEV_AUTH_ENABLED=true` | 400, 403 (cross-origin `Origin`), 404 (development sign-in off, always in production), 413, 415, 429 |
| `POST` | `/api/v1/auth/logout` | 204 (clears the cookie) | 401, 403 (cross-origin cookie request) |
| `GET` | `/api/v1/auth/me` | 200 (`owner`, `demo_mode`) | 401, 429 |
| `PATCH` | `/api/v1/auth/me` | 200 (`owner`, `demo_mode`) | 400, 401, 403 (cross-origin cookie request), 415, 429 |
| `GET` | `/api/v1/auth/demo-accounts` | 200 (`demo_mode`, `accounts`), only with `DEMO_MODE=true` | 404 (demo mode off), 429 |
| `POST` | `/api/v1/auth/demo-login` | 200 (`owner`, `session_token`, cookie), body `{"email": "...@demo.local"}`, only with `DEMO_MODE=true` | 400, 403 (not a `@demo.local` email, or a cross-origin `Origin`), 404 (demo mode off, or no such account), 415, 429 |
| `GET` | `/api/v1/community/pets` | 200 | 400 (invalid filter), 401 |
| `GET` | `/api/v1/community/reports?kind=&status=&limit=` and an area | 200 (`reports`, `lost_pets`), public | 400 (invalid filter) |
| `POST` | `/api/v1/community/reports` | 201 (`report`, and `management_token` without a session), public | 400, 401 (invalid bearer token), 403 (cross-origin), 404 (`linked_device_id` not yours), 409 (that pet has an active report), 413, 415, 429 |
| `GET` | `/api/v1/community/reports/:id` | 200 (`report`), public | 400, 401 (invalid bearer token), 404 |
| `PATCH` | `/api/v1/community/reports/:id` | 200 (`report`) | 400, 401, 403 (not its author, or cross-origin), 404, 409 (no longer active), 413, 415 |
| `GET` | `/api/v1/community/reports/:id/photos/:photo_id` | 200 (the image), public | 400, 404 |
| `POST` | `/api/v1/community/reports/:id/resolve` | 200 (`report`) | 400, 401, 403 (not its author, or cross-origin), 404, 415 |
| `POST` | `/api/v1/community/reports/:id/updates` | 201 (`update`), public | 400, 401, 403 (cross-origin), 404, 409 (no longer active), 413, 415, 429 |
| `POST` | `/api/v1/community/reports/:id/flag` | 200 (`flagged`), public | 400, 401, 403 (cross-origin), 404, 429 |
| `GET` | `/api/v1/community/ws` | 101 (WebSocket), public | 403, 405, 426 |
| `POST` | `/api/v1/devices` | 201 (includes `device_token`) | 400, 409 (duplicate `hardware_id`), 415 |
| `GET` | `/api/v1/devices` | 200 (`devices`, favorites first, then newest first) | |
| `GET` | `/api/v1/devices/:id` | 200 | 400 (malformed UUID), 404 |
| `DELETE` | `/api/v1/devices/:id` | 204 | 400, 404 |
| `POST` | `/api/v1/devices/:id/rotate-token` | 200 | 400, 404 |
| `GET` | `/api/v1/devices/:id/config` | 200 | 400, 404 |
| `PATCH` | `/api/v1/devices/:id/config` | 200 | 400 (invalid field or rule), 404, 415 |
| `PATCH` | `/api/v1/devices/:id/sharing` | 200 (the device) | 400, 404, 415 |
| `POST` | `/api/v1/devices/:id/lost` | 200 (the device) | 400, 404, 415 |
| `DELETE` | `/api/v1/devices/:id/lost` | 200 (the device) | 400, 404 |
| `PATCH` | `/api/v1/devices/:id/favorite` | 200 (the device) | 400, 404, 415 |
| `POST` | `/api/v1/devices/:id/ring` | 202 (`device`, `ring_requested_at`, `delivery`, `cooldown_seconds`) | 400, 404, 429 (rung less than 15 s ago, with `Retry-After`) |
| `POST` | `/api/v1/devices/:id/safe-zones` | 201 | 400, 404 |
| `GET` | `/api/v1/devices/:id/safe-zones` | 200 | 400, 404 |
| `PATCH` | `/api/v1/devices/:id/safe-zones/:zone_id` | 200 | 400, 404, 415 |
| `DELETE` | `/api/v1/devices/:id/safe-zones/:zone_id` | 204 | 400, 404 |
| `POST` | `/api/v1/telemetry` | 201 | 400, 401 (missing token, or a device without one), 403 (wrong token), 404 (unknown device), 409 (duplicate `recorded_at`), 413, 415, 429 |
| `POST` | `/api/v1/telemetry/batch` | 201 | 400 (any malformed point), 401, 403, 404, 409 (every point a duplicate), 413, 415, 429 |
| `GET` | `/api/v1/devices/:id/latest` | 200 | 400, 404 (unknown device or no telemetry) |
| `GET` | `/api/v1/devices/:id/history` | 200 | 400, 404 |
| `GET` | `/api/v1/devices/:id/cells` | 200 | 400, 404 |
| `GET` | `/api/v1/devices/:id/alerts` | 200 | 400, 404 |
| `POST` | `/api/v1/devices/:id/alerts/:alert_id/ack` | 200 | 400, 404 |
| `GET` | `/api/v1/ws` | 101 (WebSocket) | 401, 403, 405, 426 |
| `GET` | `/api/v1/devices/:id/ws` | 101 (WebSocket) | 400, 401, 403, 404, 405, 426 |
| `GET` | `/api/v1/push/vapid-public-key` | 200 (`public_key`) | 401, 503 (Web Push disabled) |
| `GET` | `/api/v1/push/subscriptions` | 200 (`subscriptions`) | 401 |
| `POST` | `/api/v1/push/subscriptions` | 201 (created, or updated for the same endpoint) | 400, 401, 403, 415, 503 (Web Push disabled) |
| `DELETE` | `/api/v1/push/subscriptions/:id` | 204 | 400, 401, 403, 404 |
| `GET` | `/api/v1/push/mobile-tokens` | 200 (`tokens`) | 401 |
| `POST` | `/api/v1/push/mobile-tokens` | 201 (created, or updated for the same token, which moves to the caller) | 400, 401, 403, 415 |
| `DELETE` | `/api/v1/push/mobile-tokens/:id` | 204 | 400, 401, 403, 404 |
| `GET` | `/api/v1/webhooks` | 200 (`webhooks`, never the secret) | 401 |
| `POST` | `/api/v1/webhooks` | 201 (includes `secret`, once) | 400, 401, 403, 415 |
| `PATCH` | `/api/v1/webhooks/:id` | 200 (`name`, `url`, `active` edited; no secret) | 400, 401, 403, 404, 415 |
| `POST` | `/api/v1/webhooks/:id/rotate-secret` | 200 (includes the new `secret`, once) | 400, 401, 403, 404 |
| `DELETE` | `/api/v1/webhooks/:id` | 204 | 400, 401, 403, 404 |
| `GET` | `/api/v1/deliveries` | 200 (`deliveries`, newest first) | 400 (invalid filter), 401 |
| any | `/api/v1/admin/*` | the 16 platform admin routes, see [Admin API](#admin-api) | 401, 403 (not an admin), ... |

A known path called with the wrong method returns `405` with an `allow` header
(for example `allow: GET, PATCH` on `/config`). Unknown paths return `404`.
Request bodies must be sent with `Content-Type: application/json`
(`POST /api/v1/devices/:id/lost` also accepts no body at all).

Authentication:

- `/`, `/app`, `/admin`, `/static/*`, `/health`, `providers`, `oauth/*`,
  `demo-accounts`, `demo-login` and `dev-session` are public (the `/app` and
  `/admin` pages hold no data). `/api/v1/auth/register` and `/api/v1/auth/login`
  were removed with password sign-in and answer `404` like any unknown path.
- `/api/v1/community/reports*` and `/api/v1/community/ws` are public too. A
  session is used when there is one (an expired cookie counts as none, an
  invalid bearer token is `401`), and every write from another origin is `403`,
  with or without a cookie.
- The two telemetry endpoints require the collar's device token (see
  [Collar authentication](#collar-authentication)).
- Every other endpoint (`/api/v1/devices*`, `/api/v1/community/pets`,
  `/api/v1/push/*`, `/api/v1/webhooks*`, `/api/v1/deliveries`, `logout`,
  `me`, and the other two WebSockets) requires an owner session. Without one
  it returns `401 {"error": "Authentication required"}` with
  `WWW-Authenticate: Bearer`. These endpoints never accept a `ptk_` collar
  token.
- Every `/api/v1/devices/:id...` endpoint answers a device of another owner
  exactly like a device that does not exist (`404 {"error": "Device not
  found"}`), so device ids cannot be probed. `GET /api/v1/devices` lists only
  the caller's devices. Webhooks and push subscriptions of another owner
  answer `404` the same way, and `GET /api/v1/deliveries` lists only the
  caller's deliveries.
- `/api/v1/admin/*` requires an owner session whose account is a platform
  admin; any other owner gets `403 {"error": "Admin access required"}`
  (see [Admin API](#admin-api)).

### Owner accounts

Owners sign in with Google or Apple in the browser (see
[Sign in with Google and Apple](#sign-in-with-google-and-apple)); the first
sign-in creates the account. There are no passwords. Scripts and local tools
get a session with a development session instead (`DEV_AUTH_ENABLED=true`
only, see [Development sessions](#development-sessions-dev_auth_enabledtrue-only)):

```sh
curl -X POST http://localhost:8080/api/v1/auth/dev-session \
  -H 'Content-Type: application/json' \
  -d '{"email": "me@example.com", "display_name": "Ana"}'
# 200 {"owner": {"id": "...", "email": "me@example.com", "display_name": "Ana",
#      "community_handle": null, "role": "owner", "created_at": "..."},
#      "session_token": "pts_3f9a..."}

curl -H "Authorization: Bearer $SESSION_TOKEN" http://localhost:8080/api/v1/auth/me
# 200 {"owner": {..., "community_handle": null, ...}, "demo_mode": false}

curl -X PATCH http://localhost:8080/api/v1/auth/me \
  -H "Authorization: Bearer $SESSION_TOKEN" -H 'Content-Type: application/json' \
  -d '{"community_handle": "Ana B."}'          # or null to clear it
# 200 {"owner": {..., "community_handle": "Ana B.", ...}, "demo_mode": false}

curl -X POST -H "Authorization: Bearer $SESSION_TOKEN" http://localhost:8080/api/v1/auth/logout
# 204
```

- `email` is trimmed and lowercased, must look like `local@domain.tld`, and is
  at most 254 bytes. It is unique (in any case). A Google or Apple sign-in
  creates the account with the provider's verified email, and a later
  sign-in with another provider and the same verified email is linked to the
  same account.
- `display_name` is 1 to 60 characters: the provider's name for accounts
  created by Google or Apple (else the email's local part, or `Pet Owner`),
  or the development session's. It is shown in the owner's own account (and
  the demo account list and the admin console), never on the community map.
- `community_handle` is the optional public name shown next to the owner's
  pets on the community map (`owner_handle`). It is `null` for new accounts,
  so other owners see only the pets' names. `PATCH /api/v1/auth/me` accepts
  exactly `{"community_handle": "..." | null}`: a string is trimmed and must
  be 1 to 40 characters (code points), and `null` clears it. A blank string,
  another type, an unknown field (including `display_name`), and an empty
  body return `400`. When the handle actually changes, every pet of the
  owner currently on the community map is re-broadcast to other owners as
  `community_pet_updated` with the new `owner_handle`; its position and
  `recorded_at` stay the same.
- `role` is `owner`, or `admin` for a platform admin (see
  [Admin accounts](#admin-accounts-admin_emails)). No sign-in takes it from
  the request.

Every sign-in starts a new session and sets it as a cookie (for browsers);
the demo login and the development session also return it in the body
(`session_token`, for API clients and scripts):

```text
Set-Cookie: pt_session=pts_...; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800[; Secure]
```

`Secure` is added when `COOKIE_SECURE` is true. Auth responses carry
`Cache-Control: no-store`. Session tokens are `pts_` followed by 64 lowercase
hex characters (32 random bytes). Only their SHA-256 is stored, and a session
expires 7 days after it was created; every sign-in prunes the owner's
expired sessions. Logout ends only the session it was called with and clears
the cookie (`Max-Age=0`).

#### Sign in with Google and Apple

The sign-in pages (`/app` and `/admin`) ask `GET /api/v1/auth/providers` which
providers are configured and offer **Continue with Google** and **Continue
with Apple**. Each is the OpenID Connect authorization code flow with PKCE:
`GET /api/v1/auth/oauth/:provider/start?return_to=/app` (or `/admin`) stores a
single-use, 10-minute transaction and redirects to the provider; the provider
returns to `GET /api/v1/auth/oauth/google/callback` or, with Apple's
`form_post`, `POST /api/v1/auth/oauth/apple/callback`; the API exchanges the
code, verifies the id_token against the provider's keys, signs in to (or
creates) the account, sets `pt_session` and redirects to `return_to`. A
known provider identity signs in to its account; otherwise only an email the
provider marks as verified can link the identity to an existing account or
create one. A failed sign-in redirects with `?auth_error=` `cancelled`,
`invalid_state`, `unverified_email`, `account_conflict` or `provider_error`.

The mobile app starts the same flow with `return_to=mobile` in the system
browser (ASWebAuthenticationSession or a Custom Tab). Its `state` starts
with `mobile.`, so even a callback whose transaction is gone reports back to
the app. A successful callback sets no cookie: it stores a single-use code
(`ptm_` and 64 hex digits; only its SHA-256 is kept, for 120 seconds) in the
same transaction that signs in, and redirects to
`internetofdogs://auth/callback?code=<code>`; failures go to
`internetofdogs://auth/callback?auth_error=<code>`. The app then calls
`POST /api/v1/auth/oauth/mobile-exchange` with
`{"code": "...", "code_verifier": "..."}`, which deletes the code and starts a
session in one transaction and answers
`{"owner": ..., "session_token": "pts_..."}` (`Cache-Control: no-store`), the
shape of the development and demo sign-ins. A used, expired, unknown or
malformed code is `401 {"error": "Invalid or expired sign-in code"}`.

Another Android app can declare the `internetofdogs` scheme and receive that
redirect, so the code is bound to the app that started the sign-in with PKCE
(RFC 7636): `/start` takes the S256 `code_challenge` of a verifier only the
app knows (`400` if malformed, with a `code_challenge_method` other than
`S256`, or without `return_to=mobile`), and the exchange requires that
`code_verifier`. A missing or wrong one is the same `401`, and does not use
the code up. A sign-in without a challenge (an app from before migration
`018`) needs no verifier, and refuses one.

[../docs/oauth-setup.md](../docs/oauth-setup.md) covers how it works in
detail, every setting and production check, step-by-step Google Cloud and
Apple Developer setup, local testing through a tunnel, and troubleshooting.
`scripts/verify_oauth.py` checks the whole flow end to end against a fake
OpenID provider (its docstring has the commands; CI runs it).

#### Development sessions (`DEV_AUTH_ENABLED=true` only)

`POST /api/v1/auth/dev-session` with `{"email": "...", "display_name":
"..."}` signs in to the account with this email, creating it without a
password if it does not exist. It is how `scripts/*.py` and `host-sim vopr`
sign in, since they cannot go through Google or Apple. In order:

1. Without `DEV_AUTH_ENABLED=true` (the default), and always with
   `APP_ENV=production` (which refuses to start with it anyway), it answers
   `404 {"error": "Not found"}` without reading the body or touching the
   database.
2. A browser request whose `Origin` is another site is `403 {"error":
   "Cross-origin request rejected"}`, so another web page cannot use a local
   development server to sign a visitor in. Scripts send no `Origin`.
3. The usual JSON body checks (`415`, `413`, `400`). `email` is required and
   validated like any account email; `display_name` is optional (1 to 60
   characters); without it a new account is named after the email's local
   part (or `Dev User`).
4. An existing account is signed in to unchanged: role, display name,
   community handle, devices, and linked identities stay as they are. A new
   account is a platform admin only if its email is in `ADMIN_EMAILS`; a
   `role` key in the body is ignored.

It answers `200` with `owner`, `session_token` and the `pt_session` cookie,
and every response is `cache-control: no-store`.

#### Demo accounts (`DEMO_MODE=true` only)

```sh
curl http://localhost:8080/api/v1/auth/demo-accounts
# 200 {"demo_mode": true, "accounts": [
#   {"email": "camila@demo.local", "display_name": "Camila", "pet_count": 2, "role": "owner"}, ...]}
```

Lists the owners whose email ends in `@demo.local` (seeded by
`scripts/simulate_community.py`), ordered by display name, with how many
devices each owns and its `role`. It never returns passwords: the web map and
the admin console sign in to a demo account with its email only:

```sh
curl -X POST http://localhost:8080/api/v1/auth/demo-login \
  -H 'Content-Type: application/json' -d '{"email": "sofia@demo.local"}'
# 200 {"owner": {..., "email": "sofia@demo.local", ...}, "session_token": "pts_..."}
```

The demo login answers `200` with `owner`, `session_token` and the
`pt_session` cookie, but only for an existing account whose
normalised email ends in `@demo.local`: any other email is `403`, checked
before the database, and an unknown demo email is `404 {"error": "Demo
account not found"}` (it never creates accounts). A browser request whose
`Origin` is another site is `403`. Every response is `cache-control:
no-store`.

Without `DEMO_MODE=true` (the default, and always in production) both routes
answer `404 {"error": "Not found"}` without touching the database (the demo
login does not even read the body). Other methods get `405` with `allow: GET`
and `allow: POST`.

Requests present the session as `Authorization: Bearer pts_...` (checked
first) or as the `pt_session` cookie. A cookie-authenticated request with a
method other than `GET` or `HEAD` and an `Origin` header that does not match
its `Host` is refused with `403 {"error": "Cross-origin request rejected"}`
(cross-site request forgery protection on top of `SameSite=Lax`). Bearer
requests and requests without `Origin` (scripts, CLI tools) are not affected.

### Rate limits

Uploads, sign-in and the account routes are limited per minute. Over a limit
the answer is `429 {"error": "Too many requests, try again later"}` with
`Retry-After` (seconds until the minute ends) and `Cache-Control: no-store`.

| Routes | Counted by | Limit |
| --- | --- | --- |
| `POST /api/v1/telemetry` and `/telemetry/batch`, together | collar token; without one, the `device_id` in the body | `TELEMETRY_UPLOADS_PER_MINUTE` (`1200`) |
| `/api/v1/auth/oauth/:provider/start`, both callbacks, `/oauth/mobile-exchange`, `demo-accounts`, `demo-login` and `dev-session`, together | client address (`TRUSTED_PROXY_COUNT`; IPv6 by /64) | `AUTH_REQUESTS_PER_MINUTE` (`300`) |
| `GET` and `PATCH /api/v1/auth/me`, together | owner | `AUTH_REQUESTS_PER_MINUTE` (`300`) |
| Lost & Found writes | owner, or client address without a session | per hour, see [Community Lost & Found](#community-lost--found) |

- **Every request counts**, also one that is refused. A token is counted before
  the body is read. A request without a token counts against the device it
  names, apart from that device's own collar, so knowing a device id is not
  enough to block it.
- **Collars** treat `429` as a transient failure: they keep their points and
  back off ([../protocol/README.md](../protocol/README.md), section 5).
- **A limited sign-in callback** leaves its state and cookie alone, so loading
  it again within the sign-in's 10 minutes still finishes it.
- **Not limited:** `GET /api/v1/auth/providers`, which answers a constant, and
  `POST /api/v1/auth/logout`, which ends the session it presents.
- **The defaults leave room for the test tools.** A collar in Live mode uploads
  every 15 s at most, with up to 32 batches of backlog each time, so about 130
  uploads a minute; `host-sim vopr --wakes 1000` sends over 900 for one collar
  in a few seconds, and `scripts/verify_oauth.py` about 190 sign-in requests. A
  production deployment can lower `TELEMETRY_UPLOADS_PER_MINUTE` to 150.
- **Windows are fixed minutes**, so up to twice the limit can pass around the
  end of one. Counters are in memory: a restart clears them and each API node
  has its own.
- **What this does not stop.** A client that invents a new token for every
  request gets a new counter each time. Its uploads are all refused (`403` or
  `404`), but each costs a device lookup; limit requests per address at the
  reverse proxy against that. The API does not do it itself because many
  collars share one carrier address.

### Cross-origin requests (CORS)

The web app is served by the API itself, so it needs no CORS. By default no
other origin may read a response. `CORS_ALLOWED_ORIGINS` lists the ones that
may; there is no wildcard.

| Request | Listed origin | Any other origin |
| --- | --- | --- |
| Normal request with `Origin` | The usual response, with `Access-Control-Allow-Origin: <origin>`, `Access-Control-Allow-Credentials: true` and `Access-Control-Expose-Headers: retry-after` | The usual response without CORS headers, which the browser keeps from the page |
| Preflight (`OPTIONS` with `Origin` and `Access-Control-Request-Method`), any path | `204` with the same headers, `Access-Control-Allow-Methods: GET, HEAD, POST, PATCH, DELETE` and `Access-Control-Allow-Headers: authorization, content-type, x-management-token` | `403 {"error": "Origin is not allowed"}` |

- Origins are compared exactly: another scheme, port or subdomain is another
  origin.
- An `OPTIONS` request that is not a preflight gets the router's `405`.
- With at least one origin listed, every response has `Vary: Origin`, also
  those without CORS headers, so a cache never serves one origin's copy to
  another.
- **Being listed only allows reading.** A write with the session cookie, any
  Lost & Found write, demo and development sign-in, and a WebSocket handshake
  still have to come from the API's own origin (`403`). A page of a listed
  origin writes with `Authorization: Bearer pts_...`.
- A listed origin can read everything the signed-in owner can. List only
  origins you control, and only `https://` ones in production.

### Devices

```sh
curl -X POST http://localhost:8080/api/v1/devices \
  -H 'Content-Type: application/json' \
  -d '{"name": "Luna", "hardware_id": "collar-001"}'

curl http://localhost:8080/api/v1/devices          # {"devices": [...]}, favorites first, then newest first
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
  "map_visibility": "lost_only",
  "approximate_location": true,
  "is_lost": false,
  "lost_since": null,
  "lost_expires_at": null,
  "is_favorite": false,
  "ring_requested_at": null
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
  until their token is first rotated. Until then their uploads are refused
  (see [Token-less legacy collars](#token-less-legacy-collars)).
- `battery_tier` is `normal`, `low`, or `critical` (see
  [Battery alerts](#battery-alerts)).
- `config` is the device configuration (see
  [Device configuration](#device-configuration)).
- `map_visibility` and `approximate_location` are the community map sharing
  settings (see [Sharing and the community map](#sharing-and-the-community-map)).
  `POST` accepts both as optional fields (defaults `"lost_only"` and `true`),
  so sharing with the community is opt-in.
- `is_lost`, `lost_since`, and `lost_expires_at` are the owner's lost report
  (see [Lost reports](#lost-reports)). `lost_since` and `lost_expires_at`
  are `null` while the pet is not reported lost. A report that has expired
  keeps `is_lost: true` until the owner renews or clears it, but no longer
  counts as lost on the community map.
- `is_favorite` and `ring_requested_at` (`null` if never) are described in
  [Favorites and ring requests](#favorites-and-ring-requests).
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

#### Cell observations

Both uploads may carry a top-level `cell`: the LTE cell the collar was
attached to and up to six neighbors
([protocol/README.md](../protocol/README.md), section 3.3). An invalid one
rejects the whole request with `400` (`cell: tac must be between 0 and
65535`).

```bash
curl "http://localhost:8080/api/v1/devices/$DEVICE_ID/cells?limit=10" \
  -H "Authorization: Bearer $SESSION_TOKEN"
# {"device_id":"...","count":1,"observations":[
#   {"id":"...","device_id":"...","observed_at":"...","received_at":"...",
#    "rat":"lte_cat_m","mcc":722,"mnc":7,"tac":12345,"cell_id":1000001,"pci":69,
#    "earfcn":9260,"rsrp":-103,"rsrq":-20,"rssi":-67,"sinr":-11,"neighbors":[]}]}
```

- **One row per upload** that stored at least one point, in the same
  transaction. `observed_at` is the `recorded_at` of the newest point it
  stored. An upload of duplicates only (`409`) stores nothing. A collar that
  drains a backlog sends the cell of *that* attach with every batch, so
  `observed_at` can be older than the moment the collar was on the cell;
  `received_at` is the upload.
- **Private.** A cell identity is a coarse location. It is never in an upload
  response, a community endpoint, a WebSocket frame, a webhook or a push
  notification (`scripts/privacy_probe.py`, T8). Only the device's owner reads
  it here and an admin at `/api/v1/admin/devices/:id/cells` or, grouped by
  cell, under `/api/v1/admin/cells`, all `no-store`.
- `from`, `to` and `limit` are those of `/history`; the order is newest first.
- Rows are kept until the device is deleted. Nothing resolves them to a
  position yet
  ([research/hybrid-positioning.md](../research/hybrid-positioning.md)).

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
| has none: registered before migration `003` and never rotated (`has_token: false`) | any | `401 {"error": "Missing device token"}` with `WWW-Authenticate: Bearer` |

Tokens are `ptk_` followed by 64 lowercase hex characters (32 random bytes from
`crypto.strong_random_bytes`). Only their SHA-256 is stored
(`devices.token_hash`), and comparison uses `crypto.secure_compare` on the
digests. The status codes match tracker-core's `UploadOutcome` (table in
[../protocol/README.md](../protocol/README.md), section 5, checked by
`protocol/vectors/status_outcomes.json`): `401`/`403`/
`404` mean "stop retrying, the collar needs re-provisioning", `409` means "the
point is already stored, drop it from the queue", `400` means "malformed,
drop it", and `429` (see [Rate limits](#rate-limits)) means "keep it and try
later".

##### Token-less legacy collars

Devices registered before migration `003` have no stored token. Until now they
could upload without one; **from this version on they cannot**. There is no
grace period and no setting to restore the old behavior: anyone who knew such
a device's id could write its position. The device, its history, zones and
settings stay as they are, and the collar goes on queueing points in its flash
and retries about once an hour.

Before upgrading, list the devices that will be cut off:

```sh
docker compose exec -T db psql -U internet_of_dogs -d internet_of_dogs \
  -c "SELECT id, name, hardware_id, owner_id, last_recorded_at FROM devices WHERE token_hash IS NULL;"
```

For each one, issue a token and provision the collar with it; its uploads are
accepted again at once:

- **It has an owner:** the owner rotates the token, in the web app or with
  `POST /api/v1/devices/:id/rotate-token`.
- **`owner_id` is empty** (registered before migration `004`): no account can
  see it. Give it to its owner first, then rotate the token:

  ```sql
  UPDATE devices SET owner_id = (SELECT id FROM owners WHERE email = 'owner@example.com')
  WHERE id = '<device id>' AND owner_id IS NULL;
  ```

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
  "gnss_timeout_warm_s": 75,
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
| `gnss_timeout_warm_s` | `75` | `10..300` |
| `gnss_timeout_cold_s` | `90` | `10..300` |
| `max_batches_per_wake` | `8` | `1..32` |

The `gnss_timeout_warm_s` default was `45` until migration
[011_raise_gnss_timeout_warm_default.sql](priv/migrations/011_raise_gnss_timeout_warm_default.sql),
after the first field walk ([docs/hardware-field-walk.md](../docs/hardware-field-walk.md))
showed 33 to 48 s fixes after a deep sleep with the modem supply off. The
migration changes only the column default: devices created before it keep
their stored value (and their `config_version`) until an owner patches it.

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

The configuration is private. `tracking_mode: "live"` is only private
high-frequency tracking (the collar's wake cadence): it never marks the pet
lost, never changes whether or how exactly other owners see it, and
publishes nothing on the community map. Reporting a pet lost is a separate
action, [`POST /api/v1/devices/:id/lost`](#lost-reports), which switches the
collar to `live` itself.

### Lost reports

```sh
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/lost      # 24 h report
curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/lost \
  -H 'Content-Type: application/json' -d '{"ttl_hours": 72}'
# 200 <device> with "is_lost": true, "lost_since": "...", "lost_expires_at": "..."

curl -X DELETE http://localhost:8080/api/v1/devices/$DEVICE_ID/lost    # found
# 200 <device> with "is_lost": false, "lost_since": null, "lost_expires_at": null
```

`POST /api/v1/devices/:id/lost` reports the pet lost. The body is optional:
`{"ttl_hours": N}` with an integer `N` in `1..168` sets how long the report
lasts (default `24`); other values, other types, and unknown fields return
`400`. In one transaction it sets `is_lost = true`, `lost_since`, and
`lost_expires_at = now + ttl_hours`, switches `tracking_mode` to `live`
(bumping `config_version`) if it is not `live` already, and publishes the
pet's exact last position (once it has a fix) to other owners, and to anyone
on the public [Lost & Found](#community-lost--found), unless its
`map_visibility` is `private`. Reporting a pet that is still lost renews the report: `lost_since`
is kept and only `lost_expires_at` moves, and other owners receive nothing
new.

`DELETE /api/v1/devices/:id/lost` marks the pet found: it clears the three
fields and recomputes what other owners see (a `community` pet returns to its
approximate anchor, a `lost_only` pet leaves the map). If the pet was
reported lost and is still in `live`, it goes back to `normal` (bumping
`config_version`); any other mode is kept. On a pet that is not reported
lost it succeeds and changes nothing. A [Lost & Found](#community-lost--found)
report linked to the pet is marked reunited too.

Both answer `200` with the device and publish `device_updated` (when the
device changed) and `config_updated` (when `tracking_mode` changed) to the
owner, then `community_pet_updated` or `community_pet_removed` to other
owners when what they see changed.

A report stops counting at `lost_expires_at`. From then on
`GET /api/v1/community/pets` no longer returns the pet's exact pin, and its
next fix (or sharing change) re-publishes it as a non-lost pet (approximate
for `community`, removed for `lost_only`, with the matching WebSocket
event). The device keeps `is_lost: true` with the old timestamps until the
owner reports it lost again or marks it found.

### Favorites and ring requests

```sh
curl -X PATCH http://localhost:8080/api/v1/devices/$DEVICE_ID/favorite \
  -H 'Content-Type: application/json' -d '{"is_favorite": true}'
# 200 <device> with "is_favorite": true

curl -X POST http://localhost:8080/api/v1/devices/$DEVICE_ID/ring
# 202 {"device": <device>, "ring_requested_at": "...", "delivery": "queued", "cooldown_seconds": 15}
# 429 {"error": "Collar was rung recently; wait 9s before ringing again"}   (Retry-After: 9)
```

`PATCH /api/v1/devices/:id/favorite` takes exactly `{"is_favorite": boolean}`
(a missing, `null`, or non-boolean value and unknown fields return `400`).
`GET /api/v1/devices` lists favorites first.

`POST /api/v1/devices/:id/ring` records the time of the request in
`ring_requested_at`. A device accepts one request every 15 seconds; until then
the answer is `429`, and waiting `Retry-After` seconds is enough.

**The collar does not ring yet.** `"delivery": "queued"` means that the API
stored the request. Upload responses do not carry it (`config` is unchanged)
and the firmware has no ring command, so nothing delivers it to the collar.

Both publish `device_updated` to the owner. Neither changes `config_version`
or what other owners see.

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
  -d '{"map_visibility": "community", "approximate_location": true}'
# 200 <device>
```

| `map_visibility` | Other owners see the pet |
| --- | --- |
| `community` | Always, once it has a fix |
| `lost_only` (default) | Only while it is reported lost (see [Lost reports](#lost-reports)) |
| `private` | Never, not even while reported lost |

Sharing is opt-in: a new device is `lost_only` unless `POST /api/v1/devices`
says otherwise, and migration `007` moved every existing `community` device
to `lost_only`. `tracking_mode` plays no part: a pet in `live` mode that is
not reported lost is shown exactly like one in `normal` mode.

The body accepts any non-empty subset of the two fields. Unknown fields, wrong
types, `null`, and an unknown `map_visibility` return `400`. A successful
patch publishes `device_updated` to the owner and, when what other owners see
changed, `community_pet_updated` or `community_pet_removed` to them.

`GET /api/v1/community/pets` lists the pets of other owners that are
currently published, most recently published first. The caller's own pets
are never listed:

```json
{"pets": [
  {"pet_id": "9c2e...", "name": "Coco", "owner_handle": null,
   "status": "lost", "is_lost": true,
   "latitude": -34.584215, "longitude": -58.406831,
   "is_approximate": false, "approximate_radius_m": null,
   "recorded_at": "2026-12-11T22:05:25Z"},
  {"pet_id": "6af7...", "name": "Luna", "owner_handle": "Ana B.",
   "status": "community", "is_lost": false,
   "latitude": -34.603512, "longitude": -58.381977,
   "is_approximate": true, "approximate_radius_m": 150,
   "recorded_at": "2026-12-11T22:00:25Z"}
]}
```

These ten fields are all a community pet has: no hardware id, battery, token,
safe zones, configuration, owner id, email, or display name. `pet_id` is the
device id. `owner_handle` is the owner's optional
[community handle](#owner-accounts), or `null` when they have not set one
(clients then show the pet by name only).

- **Reported lost** (an unexpired `POST .../lost`, and not `private`):
  `status: "lost"`, `is_lost: true`, the exact last position,
  `is_approximate: false`, `approximate_radius_m: null`. A lost pet is
  always shown exactly, whatever `approximate_location` says, so people
  nearby can help find it.
- **Not lost**, `community`, with `approximate_location: true` (the
  default): `status: "community"` and the static anchor of its cell, within
  150 m of the real fix (`is_approximate: true`, `approximate_radius_m: 150`).
- **Not lost**, `community`, with `approximate_location: false`: the exact
  position, `is_approximate: false`.

#### Materialized public projection

What other owners see is stored, not computed when it is read. Every write
that can change it (an upload that advances the pet's last fix, a sharing
change, a lost report or found) computes it from the real last fix
(`devices.last_*`) in the same transaction and stores it in the
`devices.community_*` columns: `community_lat`, `community_lng`,
`community_location` (a `GEOGRAPHY(POINT, 4326)` with its own partial GiST
index), `community_recorded_at`, `community_is_lost`,
`community_is_approximate`, and `community_radius_m`. They are all `NULL`
(and the flags at their defaults) while the pet is not published, and
`CHECK` constraints keep a `private` device from ever having a projection and
a `lost_only` device from having a non-lost one.

`GET /api/v1/community/pets` selects, filters, orders, and limits only these
columns, plus the pet's name and its owner's handle; its SQL never reads
`devices.last_*`. Before P0 the database preselected candidates around the
real positions and `LIMIT` truncated them before the API filtered the fuzzed
positions, so a second account with one dummy pet could turn `limit=1` into a
membership oracle on the real fix (vector V1 in
[../research/location-privacy.md](../research/location-privacy.md#23-v1-sql-prefilter-and-limit-side-channel-oracle-critical-code)).
Now the spatial filters run exactly on the published point (no widening
margin), the rows are the response with no post-filter, and `LIMIT`
truncates exactly the set the map shows, so by construction which pets come
back never depends on more than the map shows. A lost pet whose report has
expired is left out until its projection is recomputed.
[`scripts/privacy_probe.py`](#community-privacy-probe) checks this end to
end.

#### Approximate positions

The published point (the *anchor*) is a static function of the owner and the
150 m cell:

1. The real fix is snapped to a grid of 150 m × 150 m cells (`<row>`,
   `<col>`).
2. The anchor is the center of that cell plus an offset of at most 40 m
   derived from `HMAC-SHA256(k_loc, "cell:<owner_id>:<row>:<col>")`, where
   `k_loc = HMAC-SHA256(SECRET_KEY_BASE, "community-location-v1")`.

There is no time bucket and no device id in the key, and the anchor does not
depend on where inside the cell the pet is. So averaging any number of
reports converges to the anchor, never to the real position, and all pets of
one household in the same cell show the same anchor. The anchor is always
within 150 m of the real fix (a cell half-diagonal of about 106 m plus the
40 m offset), and it moves only when the pet enters another cell.

#### Change-only updates

The stored projection, and with it the REST answer and the WebSocket feed,
changes only when what other owners see changes: an approximate pet entering
a new cell, an exact (not lost) pet's coordinates changing, every upload of
a lost pet that advances its last fix (one frame per upload, for its newest
point), the pet appearing or leaving the map, a lost report or found, or a
change of its accuracy setting. A community handle change re-broadcasts the
owner's published pets with their stored projection unchanged.

So a non-lost pet that stays in one cell keeps its stored
`community_recorded_at` (that of the fix that entered the cell), and its
uploads emit no WebSocket frame: neither REST nor WebSocket clients can infer
how often its collar wakes up. Renewing a lost report or switching
`tracking_mode` publishes nothing either.

Query parameters (all optional):

- `lost_only=true|false`: only pets reported lost.
- `limit`: `1..500` (default `200`).
- A bounding box, `min_lat`, `max_lat`, `min_lng`, `max_lng` (all four, with
  `min <= max`; split a box that crosses the antimeridian into two requests),
  **or** a circle, `lat`, `lng`, `radius_m` (`0 < radius_m <= 100000`), not
  both.

Spatial filters apply to the published positions only (`community_location`),
exactly, never to the real ones, so narrowing a filter cannot reveal more
than the map already shows. `limit` applies after the filter, so a response
holds `limit` pets whenever at least that many match.

The pet's real last position (`devices.last_lat`, `last_lng`,
`last_location`, `last_recorded_at`) is updated inside the ingestion
transaction whenever a stored point is newer than it. It is private: it only
feeds the projection above, which is recomputed in the same transaction and
published to other owners only if it changed.

### Community Lost & Found

Lost and found dogs that anyone can see and post, with or without an account
or a collar:

```sh
curl 'http://localhost:8080/api/v1/community/reports?kind=lost&lat=-34.6&lng=-58.4&radius_m=5000'
# 200 {"reports": [{"id": "...", "kind": "lost", "status": "active", "pet_name": "Pancho",
#      "size": "small", "colors": "Brown", "breed": null, "has_collar": "yes", "custody_state": null,
#      "description": "...", "latitude": ..., "longitude": ..., "location_note": null,
#      "observed_at": "...", "created_at": "...", "updated_at": "...", "expires_at": "...",
#      "linked_pet_id": null, "photos": [{"id": "...", "content_type": "image/jpeg", "url": "/api/..."}],
#      "update_count": 2}],
#      "lost_pets": [{"pet_id": "...", "name": "Coco", "latitude": ..., "longitude": ...,
#      "is_approximate": false, "approximate_radius_m": null, "recorded_at": "..."}]}

curl -X POST http://localhost:8080/api/v1/community/reports -H 'Content-Type: application/json' \
  -d '{"kind": "found", "size": "medium", "colors": "Black", "has_collar": "no",
       "custody_state": "with_finder", "description": "Friendly", "latitude": -34.6, "longitude": -58.4,
       "observed_at": "2026-12-23T12:00:00Z", "contact_info": "+54 11 5555 0100",
       "photos": [{"content_type": "image/jpeg", "data_base64": "..."}]}'
# 201 {"report": {...}, "management_token": "crt_..."}

curl -X POST http://localhost:8080/api/v1/community/reports/$REPORT_ID/resolve \
  -H "X-Management-Token: $TOKEN"                                      # back home
```

- **Reports** are a pin the reporter dropped plus a description, never a collar
  position: nothing in `community_reports` comes from `devices`. `pet_name` is
  required for a lost dog and `contact_info` without an account. `observed_at`
  is within the last year. The list takes `kind`, `status` (`active`, the
  default, or `reunited`), `limit` (at most 500) and the bounding box or circle
  of `GET /api/v1/community/pets`.
- **`lost_pets`** are the pets their owners reported lost with a collar, read
  from the same [public projection](#materialized-public-projection) as the
  community map and only while the report lasts. A pet that is not lost, or is
  `private`, is never listed, and neither is its owner's handle.
- **Who manages a report.** The owner whose session posted it, or whoever has
  its `crt_` token: a visitor gets it once, in the `201`, and the database keeps
  only its SHA-256. The token goes in `X-Management-Token` or in the body's
  `management_token`. The manager can `PATCH` the report and mark it reunited.
- **Contact details** are only in `GET .../reports/:id`, never in the list or in
  an event, and are hidden from everyone but the manager once the report is
  reunited or expired.
- **Photos** (at most 3 of 2 MiB: JPEG, PNG or WebP) are checked by their bytes
  and rebuilt from an allowlist of segments before they are stored, so EXIF, GPS,
  XMP, IPTC, comments, thumbnails and anything appended to the file are gone
  ([`lib/internet_of_dogs/domain/photo.ex`](lib/internet_of_dogs/domain/photo.ex)).
  The pixels are not recompressed. ICC profiles go too, and a photo that relies
  on the EXIF orientation shows unrotated; the web app avoids both by redrawing
  photos first. Animations are refused.
- **`linked_device_id`** links a lost report to one of the owner's collars, once
  per pet at a time. `linked_pet_id` is only public while the pet itself is.
  Marking the pet found marks its report reunited.
- **Updates** are a `comment`, a `sighting` with its own pin, or a `match_link`
  with the `linked_report_id` of a report of the other kind, which both reports
  then show. An owner who gives no `author_name` appears by their community
  handle, or as "Member".
- **Lifetime.** A report leaves the map after 30 days; any edit renews it. Rows
  are kept.
- **Abuse.** Limits per hour (`COMMUNITY_*_PER_HOUR`) count by owner, or by
  address without a session (IPv6 by /64), in memory of each API node, and
  answer `429` with `Retry-After`. A flag counts once per client and day. Nothing
  is hidden automatically: a platform admin removes a report, which makes it
  `404` for everyone (browsers may keep a photo they already loaded for a day).

#### Lost & Found end-to-end check

`scripts/verify_community_reports.py` (standard library only) checks all of the
above against a running stack: reading without a session, a found report whose
photos are full of metadata, a lost report managed with its token, a collar's
lost report and its privacy, updates and cross-links with their events, flags,
the admin removal and its audit entry, and the rate limit:

```sh
DEV_AUTH_ENABLED=true ADMIN_EMAILS=ci-admin@example.com TRUSTED_PROXY_COUNT=1 \
  docker compose up --build -d --wait
python3 scripts/verify_community_reports.py --admin-email ci-admin@example.com
```

With `TRUSTED_PROXY_COUNT=1` each of its personas has an address of its own, so
it can run any number of times; without it, once per hour and API start.

### Alert delivery: Web Push, mobile push and webhooks

Every alert (`exited_safe_zone`, `entered_safe_zone`, `low_battery`,
`critical_battery`) is delivered to each of the owner's push subscriptions,
mobile push tokens and active webhooks:

- **Transactional outbox.** The ingestion transaction that stores an alert
  also inserts one `pending` row per target into `alert_deliveries`, so an
  alert is never stored without its deliveries (and never delivered if the
  upload rolls back). After the commit, the telemetry handler wakes the
  delivery worker.
- **Delivery worker.** A supervised `GenServer`
  ([`InternetOfDogs.DeliveryWorker`](lib/internet_of_dogs/delivery_worker.ex)) runs a
  batch when it starts, when woken, and every `DELIVERY_POLL_MS`, which also
  picks up retries and deliveries left pending by a restart. A batch leases up to 16 due deliveries in one
  statement (`FOR UPDATE SKIP LOCKED`, moving `next_attempt_at` 60 s ahead so
  no other worker or API instance claims them meanwhile) and sends them
  concurrently with OTP's `httpc` (10 s timeout, redirects never followed,
  no automatic resend of a `503` with `Retry-After`, HTTPS peers verified
  against the system CA store).
- **At least once, keyed by the alert id.** Every attempt of every channel
  carries `X-Internet-Of-Dogs-Delivery-Id: <alert id>` (also `Idempotency-Key` for
  webhooks, the Web Push `Topic`, and `data.alert_id` of a mobile push
  message). A response can be lost after the receiver processed it, so
  receivers must use the alert id to process each alert once.

| Outcome of an attempt | Result |
| --- | --- |
| `2xx` | `delivered` |
| `408`, `425`, `429`, `5xx`, or no response (connection error, timeout) | Retry after `DELIVERY_RETRY_BASE_MS × 2^(attempts − 1)` (at most 5 minutes), or after `Retry-After` seconds if that is longer. `dead_letter` once `DELIVERY_MAX_ATTEMPTS` attempts failed |
| Web Push `404` or `410` | `dead_letter`, and the push subscription is deleted (the browser unsubscribed or it expired) |
| Mobile push `404` or `410`, or a `2xx` whose Expo push ticket is `DeviceNotRegistered` | `dead_letter`, and the mobile push token is deleted (the app was uninstalled or the token expired) |
| Mobile push `2xx` with an Expo `MessageRateExceeded` ticket, or with no readable push ticket | Retry, like a `5xx` |
| Mobile push `2xx` with any other Expo error ticket (`MessageTooBig`, `InvalidCredentials`, ...) | `dead_letter` (the token is kept) |
| `3xx` (redirects are not followed) or any other `4xx` | `dead_letter` |
| The webhook was deleted or deactivated, or the subscription or mobile push token deleted, before the attempt | `dead_letter` without an attempt |
| The URL is no longer allowed (`http://` with `ALLOW_INSECURE_DELIVERY_URLS=false`), Web Push is disabled, or a stored mobile push token is malformed | `dead_letter` without an attempt |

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
X-Internet-Of-Dogs-Event: alert
X-Internet-Of-Dogs-Delivery-Id: 5f0c...   (the alert id; also Idempotency-Key)
X-Internet-Of-Dogs-Timestamp: 1765000000  (Unix seconds of this attempt)
X-Internet-Of-Dogs-Signature: sha256=<hex HMAC-SHA256(secret, timestamp + "." + raw body)>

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
X-Internet-Of-Dogs-Delivery-Id: <alert id>
```

The JWT is signed with the VAPID private key (ES256, raw `R || S`
signature), with `aud` set to the push endpoint's origin, `exp` 12 hours
ahead, and `sub` set to `VAPID_SUBJECT`.

#### Mobile push (Expo)

The iOS and Android apps get an Expo push token from `expo-notifications`
(`getExpoPushTokenAsync`) and register it:

```sh
curl -X POST http://localhost:8080/api/v1/push/mobile-tokens -H "Authorization: Bearer $SESSION" \
  -H 'Content-Type: application/json' \
  -d '{"platform": "ios", "token": "ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]",
       "device_label": "Ana'"'"'s iPhone"}'
# 201 {"id":"...","platform":"ios","provider":"expo",
#      "token":"ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]","device_label":"Ana's iPhone",
#      "created_at":"...","updated_at":"..."}

curl http://localhost:8080/api/v1/push/mobile-tokens -H "Authorization: Bearer $SESSION"
# 200 {"tokens":[...]}   (oldest first)
curl -X DELETE http://localhost:8080/api/v1/push/mobile-tokens/$TOKEN_ID -H "Authorization: Bearer $SESSION"
# 204, or 404 for an unknown token or another owner's
```

- `platform` is `ios` or `android`. `provider` is optional and must be
  `expo` (the only provider so far). `token` is trimmed and must be
  `ExponentPushToken[...]` or `ExpoPushToken[...]` with something between the
  brackets, at most 512 characters, with no whitespace or control
  characters. `device_label` is an optional name for the install (at most
  120 characters; blank means none).
- Registering the same token again updates its `platform`, `provider` and
  `device_label`, bumps `updated_at` and keeps its id, so the app can
  register on every start.
- A token names one app install, so it belongs to one owner at a time
  (`UNIQUE (token)`). When another owner registers it, it moves to them in
  one statement, with the same id, and the previous owner's alerts stop going
  to that phone: new ones are not enqueued for it, and pending ones are
  `dead_letter`. This covers a session that expired, whose app could not
  delete its token. The app should still delete it on sign-out, so that
  alerts stop before somebody else signs in.
- Unlike Web Push, mobile push needs no server keys and is never `503`.

Each delivery is a `POST` of one message to `EXPO_PUSH_URL`, with
`Content-Type: application/json`, `Accept: application/json`,
`Authorization: Bearer <EXPO_ACCESS_TOKEN>` when that is set, and
`X-Internet-Of-Dogs-Delivery-Id: <alert id>`:

```json
{"to": "ExponentPushToken[xxxxxxxxxxxxxxxxxxxxxx]", "title": "Low battery",
 "body": "Luna battery is low (15%)",
 "data": {"alert_id": "5f0c...", "device_id": "...", "safe_zone_id": null,
          "alert_type": "low_battery", "recorded_at": "..."},
 "sound": "default", "priority": "high", "channelId": "battery_alerts"}
```

`title` is `Left safe zone`, `Entered safe zone`, `Low battery` or
`Critical battery`; `body` is the alert message, shortened (whole
characters, then `…`) if the message would exceed Expo's 4096-byte limit.
`channelId` is the Android notification channel, `geofence_alerts` for safe
zone alerts and `battery_alerts` for battery alerts, so the app must create
both channels. The Expo Push API answers `200` with a push ticket,
`{"data": {"status": "ok", "id": ...}}` or `{"data": {"status": "error",
"details": {"error": "DeviceNotRegistered"}, ...}}`, which decides the
outcome (see the table above). `last_error` names only the Expo error code,
never the token. The worker does not fetch Expo push receipts, so a message
Expo accepted counts as `delivered` even if APNs or FCM later drops it.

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
`dead_letter`), and `limit` (`1..200`, default 50). `channel` is `webhook`,
`web_push` or `mobile_push` (whose `target_id` is the mobile push token). `next_attempt_at` is set only while a delivery is `pending`;
`last_status_code` and `last_error` describe the latest attempt.

#### Delivery end-to-end check

`scripts/verify_deliveries.py` (standard library only) starts a fake
receiver on an ephemeral port, signs in two new owners through
`POST /api/v1/auth/dev-session`, each with a webhook and a push subscription
pointing at it, raises a low-battery alert for each,
and checks five scenarios, then two for mobile push (five more owners for the
sixth, four of them with an Expo push token):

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
6. Mobile push (only with `--expo-port`): a fake Expo Push API on that port
   checks every message (fields, `Accept`, the Bearer `EXPO_ACCESS_TOKEN`,
   the alert id). A `MessageRateExceeded` ticket is retried after the
   backoff, then `delivered`; a `DeviceNotRegistered` ticket is
   `dead_letter` after 1 attempt and deletes the token; a token deleted
   while its delivery waits for a retry (`503`, `Retry-After: 2`) is dead
   lettered without another message, and so is one whose token another owner
   registers meanwhile.
7. The mobile token API: `400` for each kind of invalid registration,
   `201` on registration and re-registration (same id), trimming, listing,
   tenant isolation, a token moving to the owner who registers it last, and
   `DELETE` (`204`, then `404`).

Start the stack with short retry settings. The API container reaches the
receiver on the Docker host as `host.docker.internal` (mapped to the host
gateway in `docker-compose.yml`, so this also works on Linux):

```sh
DEV_AUTH_ENABLED=true DELIVERY_RETRY_BASE_MS=150 DELIVERY_POLL_MS=100 \
  DELIVERY_MAX_ATTEMPTS=3 docker compose up --build -d --wait
python3 scripts/verify_deliveries.py --base-url http://localhost:8080 \
  --receiver-host host.docker.internal
```

To check mobile push too, start the stack with the fake Expo Push API as
`EXPO_PUSH_URL` (the script listens on that fixed port) and pass the same
port and access token, as CI does:

```sh
DEV_AUTH_ENABLED=true DELIVERY_RETRY_BASE_MS=150 DELIVERY_POLL_MS=100 \
  DELIVERY_MAX_ATTEMPTS=3 EXPO_PUSH_URL=http://host.docker.internal:19099/--/api/v2/push/send \
  EXPO_ACCESS_TOKEN=ci-expo-access-token docker compose up --build -d --wait
python3 scripts/verify_deliveries.py --base-url http://localhost:8080 \
  --receiver-host host.docker.internal --expo-port 19099 --expo-access-token ci-expo-access-token
```

Use `--receiver-host 127.0.0.1` for an API running directly on the host.
`--max-attempts` and `--retry-base-ms` must match the API's settings, and
the receiver listens on all interfaces unless the receiver host is loopback
(`--bind` overrides it). Each run signs in new owners, so it can be
repeated against the same database.

## Database migrations

The schema is managed by versioned SQL files in `priv/migrations/`, applied by
the API itself ([`lib/internet_of_dogs/db/migrations.ex`](lib/internet_of_dogs/db/migrations.ex),
run at startup by [`lib/internet_of_dogs/db/migrator.ex`](lib/internet_of_dogs/db/migrator.ex)).
The files are bundled into the release, so no separate migration tool or init
script is needed. The runner works like this:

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
INFO Applied migration 007_community_privacy_hardening
INFO Applied migration 008_admin_roles_and_audit
INFO Applied migration 009_oauth_identities
INFO Applied migration 010_mobile_push_tokens
INFO Applied migration 011_raise_gnss_timeout_warm_default
INFO Applied migration 012_mobile_oauth_handoff
INFO Applied migration 013_device_favorites_and_ring
INFO Applied migration 014_oauth_app_return_to
INFO Applied migration 015_community_reports_and_photos
INFO Applied migration 016_cell_tower_observations
INFO Applied migration 017_unique_mobile_push_token
INFO Applied migration 018_mobile_oauth_pkce
INFO Database schema is up to date: 18 migration(s) applied now, 0 already applied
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

1. Create the next file, for example `priv/migrations/014_add_device_notes.sql`:

   ```sql
   -- 014: free-form notes per device.
   ALTER TABLE devices ADD COLUMN IF NOT EXISTS notes TEXT;
   ```

2. From the repository root, run
   `docker build -f backend/Dockerfile --target test .`. The unit tests load
   and parse every
   bundled migration, so malformed names and duplicate numbers fail here.
3. Rebuild and restart the API (`docker compose up --build -d`). The log
   reports `Applied migration 014_add_device_notes`.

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
- A top-level statement must not return a column type Postgrex cannot
  decode, such as PostGIS `geometry` or `geography` (`void` is fine). Wrap
  such calls as `SELECT 1 FROM ...` (for example
  `SELECT 1 FROM set_chunk_time_interval(...)`) or use `PERFORM` inside a `DO`
  block. Otherwise the run fails without committing anything.

Inspect the applied migrations:

```sh
docker compose exec -T db psql -U internet_of_dogs -d internet_of_dogs \
  -c "SELECT version, checksum, applied_at FROM schema_migrations ORDER BY version;"
```

### Upgrading a database created before migrations

Earlier versions created the schema with a first-boot script,
`db/init/001_schema.sql`. That script ran only when the data volume was
created, and `docker-compose.yml` no longer mounts it. Its statements are now
`001_initial_schema.sql`, unchanged and still idempotent, so no manual step is
needed. On first startup against such a database, the API re-applies `001` as
a no-op, applies `002` to `008`, and records them. Existing data is kept,
apart from the sharing downgrade of migration `007` described below.

Migration `003` gives existing devices the default configuration, battery tier
`normal`, and no token (`token_hash` is `NULL`), so their collars keep
uploading without a token until one is issued with `rotate-token`.

Migration `004` adds owner accounts and sessions. Existing devices get
`owner_id = NULL`, `map_visibility = 'community'` (downgraded to
`lost_only` by `007`), and `approximate_location = true`, and their last
position is backfilled from
their newest telemetry point. A device without an owner keeps ingesting
telemetry, but no owner can see it (it is not listed, its endpoints return
`404`, and it is not on the community map). There is no claim flow yet:
assign it in SQL if needed, for example
`UPDATE devices SET owner_id = (SELECT id FROM owners WHERE email = 'me@example.com') WHERE hardware_id = 'collar-001';`.

Migration `007_community_privacy_hardening` is phase P0 of
[../research/location-privacy.md](../research/location-privacy.md#51-phases):

- **Opt-in sharing:** `devices.map_visibility` defaults to `lost_only`, and
  every existing `community` device is downgraded to `lost_only` (the
  project is pre-production, and those devices were created under the old
  default). Owners opt back in with `PATCH .../sharing`. The downgrade runs
  only while the projection columns below do not exist yet, so re-running
  the file never revokes a later opt-in.
- **`owners.community_handle`:** the optional public handle, `NULL` by
  default, trimmed and 1 to 40 characters (`CHECK`).
- **Explicit lost state:** `devices.is_lost` (default `false`),
  `lost_since`, and `lost_expires_at`, consistent by `CHECK` (all set with
  `lost_expires_at > lost_since`, or not lost and both `NULL`). Lost is no
  longer derived from `tracking_mode = 'live'`; existing devices start not
  lost.
- **Materialized projection:** the `devices.community_*` columns (see
  [Sharing and the community map](#materialized-public-projection)), `NULL`
  for every existing device until its next fix or sharing change, with
  `CHECK` constraints that keep them consistent, never set for `private`
  devices, and only set for `lost_only` devices while lost.
- **Index swap:** `idx_devices_published_location_gist`, a partial GiST
  index on `community_location`, replaces
  `idx_devices_community_location_gist` (on the real `last_location`), which
  only served the old community prefilter.

Migration `008_admin_roles_and_audit` adds the platform admin role and the
audit log (see [Platform admin](#platform-admin)). Every existing account
stays an owner (`owners.role` defaults to `owner`) until it is listed in
`ADMIN_EMAILS` at a start, and `admin_audit_logs` starts empty. Like every
migration it is idempotent (`IF NOT EXISTS`).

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
  `approximate_location`, and the real last position (`last_lat`,
  `last_lng`, a `GEOGRAPHY(POINT, 4326)` `last_location`, and
  `last_recorded_at`), with an index on `owner_id`. Migration `007` made
  `lost_only` the `map_visibility` default and added the lost report
  (`is_lost`, `lost_since`, `lost_expires_at`) and the materialized public
  projection (`community_lat`, `community_lng`, `community_location`,
  `community_recorded_at`, `community_is_lost`, `community_is_approximate`,
  `community_radius_m`) with the `CHECK` constraints `devices_lost_state`,
  `devices_private_never_published`, `devices_lost_only_guard`, and
  `devices_community_projection_consistent`. It replaced `004`'s partial GiST
  index on `last_location` (`idx_devices_community_location_gist`) with
  `idx_devices_published_location_gist`, a partial GiST index on
  `community_location` for published devices.
- **`owners`**: owner accounts. `email` is unique and stored lowercased.
  `password_hash` held the PBKDF2 PHC string of the removed password
  sign-in: migration `009` made it nullable, accounts created since (by
  Google, Apple, or a development session) have none, and the API no longer
  reads it (older hashes are left in place, unused). Migration `007` added
  the optional public `community_handle` (`NULL`, or trimmed and 1 to 40
  characters). Migration `008` added `role` (`owner` by default, or
  `admin`; `CHECK`) with the partial index `idx_owners_admin_role` on the
  admins, which the last-admin check locks before demoting one.
- **`owner_identities`** (migration `009`): the Google and Apple identities
  linked to each owner, keyed by the provider's immutable subject
  (`UNIQUE (provider, provider_subject)`), at most one per provider and
  owner (`UNIQUE (owner_id, provider)`), with the email and
  `email_verified` the provider last asserted.
- **`oauth_transactions`** (migration `009`): the single-use state of each
  sign-in in progress (the SHA-256 of `state`, the nonce, the PKCE verifier,
  and `return_to`, which a `CHECK` limits to `/app`, `/admin` and `mobile`:
  migration `012` added `mobile`, and `014` replaced `/` with `/app`),
  deleted by its callback or once expired. `mobile_code_challenge` (migration
  `018`) is the mobile app's own PKCE challenge, `NULL` without one.
- **`oauth_mobile_codes`** (migration `012`): the single-use codes that hand
  a mobile sign-in from the browser to the app: the SHA-256 of the code
  (primary key, 64 lowercase hex digits by `CHECK`), its owner (`ON DELETE
  CASCADE`), the sign-in's `mobile_code_challenge` (migration `018`),
  `expires_at` (indexed) and `created_at`. The exchange deletes the code;
  expired ones are deleted whenever a new one is stored.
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
- **`cell_observations`** (migration `016`): a TimescaleDB hypertable
  partitioned by `observed_at`, with primary key `(device_id, observed_at,
  id)`: the serving cell of an upload (`rat`, `mcc`, `mnc`, `tac`, `cell_id`,
  nullable radio fields, all with `CHECK` bounds) and up to six `neighbors`
  (`JSONB`, only the fields the modem reported). `ON DELETE CASCADE` from
  `devices`. Private: see [Cell observations](#cell-observations).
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
- **`mobile_push_tokens`** (migration `010`): an owner's mobile app push
  tokens: `platform` (`ios` or `android`), `provider` (`expo`, the default
  and only value), `token` (`ExponentPushToken[...]`), optional
  `device_label`, `created_at`, `updated_at` (bumped when the token is
  registered again). `UNIQUE (token)`: a token belongs to one owner, the last
  to register it (migration `017`; until then `UNIQUE (owner_id, token)`).
  `ON DELETE CASCADE` from `owners`; index on `owner_id`.
- **`alert_deliveries`** (migration `006`; `mobile_push` added by `010`):
  the delivery outbox, one row per alert and target: `channel` (`web_push`,
  `webhook` or `mobile_push`), `target_id` (the subscription, webhook or
  mobile push token; no foreign key, since it points at any of the three tables),
  `idempotency_key` (the alert id), `status` (`pending`, `delivered`,
  `dead_letter`), `attempts`, `max_attempts`, `next_attempt_at` (when due, or
  the end of the worker's lease), `last_status_code`, `last_error`,
  `delivered_at`, `dead_lettered_at`. `UNIQUE (alert_id, channel, target_id)`
  makes enqueueing idempotent; `ON DELETE CASCADE` from `owners` and
  `alerts`. A partial index on `(next_attempt_at, created_at) WHERE status =
  'pending'` serves the worker, and `(owner_id, created_at DESC)` the listing.
- **`community_reports`** (migration `015`): public lost and found reports:
  `kind`, `status` (`active` past `expires_at` reads as `expired`), the pin
  (`lat`, `lng` and `location`), the description and contact
  fields, `flag_count`, and who manages it: `owner_id` or
  `management_token_hash` (SHA-256). `linked_device_id` is the collar it is
  about. Both references are `ON DELETE SET NULL`, so no `CHECK` depends on
  them. A partial GiST index on `location` serves active reports.
- **`community_report_photos`** (migration `015`): up to three sanitized photos
  per report, as `BYTEA` of at most 2 MiB. `UNIQUE (report_id, position)`; `ON
  DELETE CASCADE` from `community_reports`.
- **`community_report_updates`** (migration `015`): comments, sightings (the
  only ones with a pin) and links to another report (`linked_report_id`). `ON
  DELETE CASCADE` from `community_reports`.
- **`admin_audit_logs`** (migration `008`; the community report values added by
  `015`): one row per admin support
  action, written in the same transaction as the change: `actor_owner_id`
  (references `owners`, `ON DELETE SET NULL`), `actor_email` (copied),
  `action` and `target_type` (`CHECK`ed against the five actions and
  `owner`, `device`, `delivery`, `community_report`), `target_id` (no foreign
  key, since it points at one of four tables), `metadata` (`JSONB`, never a secret) and
  `created_at`. Indexes on `(created_at DESC, id)` for the listing and
  `(target_type, target_id, created_at DESC)`.
- **`schema_migrations`**: applied migrations (see
  [Database migrations](#database-migrations)).

PostGIS points are always built as `ST_MakePoint(longitude, latitude)`.

Verify the extensions and the hypertable:

```sh
docker compose exec -T db psql -U internet_of_dogs -d internet_of_dogs \
  -c "SELECT hypertable_name FROM timescaledb_information.hypertables;" \
  -c "SELECT extname, extversion FROM pg_extension;"
```

## Implementation notes

The details of the implementation that clients, scripts, and existing
databases depend on:

- **Schema and migrations.** The `priv/migrations` files are applied by a
  runner with a `schema_migrations` table, an advisory lock, lexical
  ordering, a statement splitter, lowercase SHA-256 checksums (with
  checksum-mismatch and renamed-file detection), a single transaction, and
  30 one-second retries while the database starts. The HTTP listener only
  starts after migrations succeed, and a database that is already up to
  date starts with `0 migration(s) applied now`.
- **JSON.** Response bodies have a fixed form: key order
  (`Jason.OrderedObject`), float formatting (shortest round trip), RFC 3339
  timestamps with fractional seconds only when non-zero,
  `content-type: application/json; charset=utf-8`, and `{"error": "..."}` for
  every error, including the `500` of a crash. Decode errors name the field
  path, for example `Missing required field: points.0.longitude`.
- **No `Plug.Parsers`.** A request body is only read by the handler that
  takes one, after routing, so method (`405` + `allow`) and route (`404`)
  checks come first (only a CORS preflight is answered before routing). Then the `Content-Type` check (`415` + `accept`), the
  8,000,000-byte limit (`413`), and the JSON parse (`400`)
  ([`lib/internet_of_dogs_web/json_body.ex`](lib/internet_of_dogs_web/json_body.ex)).
- **Paths and static files.** Segments are matched raw after dot-segment
  resolution (`/api/../health` is `/health`; `/heal%74h` is unknown), HEAD is
  answered as GET, and `/static/*` has its own MIME table, `ETag` /
  `If-None-Match`, ranges, and traversal protection
  ([`lib/internet_of_dogs_web/plugs/normalize_path.ex`](lib/internet_of_dogs_web/plugs/normalize_path.ex),
  [`lib/internet_of_dogs_web/static_files.ex`](lib/internet_of_dogs_web/static_files.ex)).
  Responses are never compressed, and carry no `vary` header unless
  `CORS_ALLOWED_ORIGINS` is set.
- **Owner auth.** A session is a `pts_` token, of which only the SHA-256
  digest is stored (`owner_sessions.token_hash`). Owners sign in with
  Google or Apple; there are no passwords.
- **Live updates.** 15 event types, each one JSON frame. Filtering is
  done per subscriber by a `Phoenix.PubSub.Sender`
  (see [WebSockets](#websockets)), so an owner never receives another
  owner's private events or community frames about their own pets.
- **URLs and strings.** Webhook URLs, push endpoints, the VAPID `aud`, and
  the same-origin check use OTP's `uri_string` and grapheme-aware `string`
  functions. Request headers are the exception: `Authorization`, `Cookie`,
  `X-Device-Token`, `Origin`, and `Host` can carry bytes that are not UTF-8,
  on which those functions raise, so tokens, cookies, and the two sides of
  the same-origin check are handled as bytes and such a header is simply a
  bad credential (`401`) or another origin (`403`). One OTP difference is undone in
  [`lib/internet_of_dogs/domain/url.ex`](lib/internet_of_dogs/domain/url.ex): OTP 28.5
  rejects ports of more than five digits, which OTP 28.4 parsed
  (`https://h:000443/` is port 443).
- **Transport errors** of deliveries are stored as OTP prints them (`~0p`),
  so their text can differ between OTP releases (an `ssl` alert names a
  source line of `tls_record.erl`, for example).

## Project layout

```
backend/
├── Dockerfile                 # builder (hexpm/elixir, mix release) → test (opt-in) →
│                              # runtime (alpine:3.25.1, non-root); build context: the repository root
├── Dockerfile.dockerignore    # context allowlist: backend/ (minus build outputs, scripts) + ../protocol/vectors
├── docker-compose.yml         # db (TimescaleDB + PostGIS) and api services
├── mix.exs, mix.lock          # Phoenix, Bandit, Ecto SQL, Postgrex, Phoenix.PubSub, WebSockAdapter, Jason
├── .formatter.exs             # mix format --check-formatted (CI)
├── config/                    # framework wiring only; runtime settings come from the environment
│                              # (InternetOfDogs.Config); test.exs starts no database or listener
├── scripts/simulate_collar.py # end-to-end simulator: owners, tenant isolation, community map
│                              # (+ --verify-ws WebSocket checks)
├── scripts/simulate_community.py # five demo owners and ten live pets for the community map
│                              # (+ --verify multi-user checks)
├── scripts/privacy_probe.py   # adversarial community map probe: LIMIT oracle, live
│                              # decoupling, default visibility, duplicate frames (--verify)
├── scripts/verify_deliveries.py # fake receiver: Web Push and webhook delivery end to end
├── scripts/verify_admin.py    # platform admin API and /admin console end to end
├── scripts/verify_community_reports.py # public Lost & Found end to end: photos, tokens, limits, removal
├── scripts/verify_oauth.py    # Sign in with Google and Apple end to end, with a fake OpenID provider
│                              # (scripts sign in through POST /api/v1/auth/dev-session)
├── priv/
│   ├── migrations/            # versioned SQL migrations (NNN_description.sql), applied at startup
│   └── static/                # live map: index.html, styles.css, app.js, auth.js (sign-in),
│                              # community.js (community layer), lost-found.js and report-form.js
│                              # (public Lost & Found), api.js, ... (Leaflet + OSM);
│                              # admin console: admin.html, admin.css, admin.js, admin-api.js
├── lib/
│   ├── internet_of_dogs/
│   │   ├── application.ex     # supervision tree: config, Repo, migrations, ADMIN_EMAILS
│   │   │                      # promotion, then PubSub, the delivery worker and the endpoint
│   │   ├── admin_bootstrap.ex # startup step: promotes the existing ADMIN_EMAILS accounts
│   │   ├── config.ex          # environment variables, bounds, production checks
│   │   ├── oauth.ex, oauth/   # Sign in with Google and Apple: PKCE, provider client, id_token (RS256)
│   │   │                      # checks, JWK Set cache, Apple ES256 client secret
│   │   ├── context.ex         # settings resolved once at startup (:persistent_term)
│   │   ├── repo.ex            # Ecto repo (Postgrex pool)
│   │   ├── db.ex, db/         # parameterised SQL queries per table
│   │   │   ├── migrations.ex  # migration runner: discovery, statement splitter, checksums, lock
│   │   │   └── migrator.ex    # startup step: runs the migrations, retried while the DB starts
│   │   ├── domain/            # pure types, validation, JSON encoding, geofence and battery
│   │   │                      # state machines, device config and token rules, owners,
│   │   │                      # sessions, sharing, community projection and anchors,
│   │   │                      # P-256, VAPID, RFC 8291 Web Push, webhook signing, delivery retries
│   │   ├── ingest.ex          # transactional telemetry pipeline: auth, geofences, battery tier,
│   │   │                      # alert delivery outbox
│   │   ├── delivery_worker.ex # supervised GenServer: sends Web Push and webhook deliveries, retries
│   │   ├── rate_limiter.ex    # fixed-window counters in ETS: uploads, sign-in, Lost & Found writes
│   │   ├── http_client.ex     # outgoing requests over :httpc (the worker takes an injectable sender)
│   │   └── events.ex          # live events over Phoenix.PubSub: topics, per-subscriber filters
│   └── internet_of_dogs_web/
│       ├── endpoint.ex        # Bandit endpoint: plugs, no Plug.Parsers
│       ├── router.ex          # path/method dispatch, 405 + allow, 404
│       ├── plugs/             # raw path normalisation, request log, CORS allowlist
│       ├── auth.ex            # owner sessions (Bearer or cookie), the admin check, and the
│       │                      # same-origin check
│       ├── client_ip.ex       # the address of a visitor, behind TRUSTED_PROXY_COUNT proxies
│       ├── json_body.ex, guards.ex, responses.ex  # request body, checks, JSON responses
│       ├── static_files.ex    # the live map, the admin console page and /static/*
│       ├── live_socket.ex     # WebSocket connection (WebSock)
│       └── controllers/       # one module per resource (auth, devices, community, admin, ...),
│                              # plus the WebSocket handshake; publish events after writes
└── test/                      # ExUnit tests (no database), including protocol_vectors_test.exs
                               # (the shared ../protocol/vectors/*.json); test/support/ holds
                               # the in-memory delivery receiver, a database stand-in with
                               # transactions, and who may call each route of the router
```
