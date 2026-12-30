# Internet of Dogs roadmap

This is the living roadmap for `internet-of-dogs`: collar hardware, firmware, backend,
web/companion app, and the verification infrastructure that ties them together.

- **What has landed:** [CHANGELOG.md](CHANGELOG.md). Test counts and image
  sizes for merged work live there and are not repeated here.
- **How to build, run, and use each component:** [README.md](README.md),
  [backend/README.md](backend/README.md), [firmware/README.md](firmware/README.md),
  and [docs/live-demo.md](docs/live-demo.md) (a guided walkthrough of the
  community map demo and the platform admin console).
- **What has run on physical hardware:** the verbatim bench captures from
  one LILYGO T-SIM7080G-S3 in
  [docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md),
  [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md), and
  [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md),
  the first untethered field walk of the same board on the production
  backend, reconstructed from the stored telemetry, in
  [docs/hardware-field-walk.md](docs/hardware-field-walk.md), and the
  redacted AT transcript and HTTP exchange of a `201` upload in
  [docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md).
- **Why the design looks the way it does:**
  [research/hardware-research.md](research/hardware-research.md) (collar
  hardware, radios, GNSS comparison),
  [research/power-budget.md](research/power-budget.md) (wake-cycle energy
  model, battery sizing, peak-current/brownout budget, and monthly cellular
  data estimate),
  [research/firmware-architecture.md](research/firmware-architecture.md)
  (firmware stack, transport, storage, and failure-mode design),
  [research/deterministic-fault-simulation.md](research/deterministic-fault-simulation.md)
  (V4 simulator architecture, determinism rules, and fault-model trade-offs),
  [research/COMPARISONS.md](research/COMPARISONS.md) (commercial trackers and
  the head-to-head trial protocol),
  [research/backend-and-database.md](research/backend-and-database.md)
  (database and runtime choice),
  [research/location-privacy.md](research/location-privacy.md) (community
  map threat model, home-address protection architecture, and adversarial
  verification matrix; its phase P0 landed in [#34], and P1 and P2 are B5's
  open work), and
  [research/jepa-behavior-intelligence.md](research/jepa-behavior-intelligence.md)
  (exploratory proposal for temporal JEPA behavior, routine, and anomaly
  modeling over IMU + GNSS windows; not a milestone, and deferred until after
  reliable tracking and IMU data collection).
- **What CI runs:** [.github/workflows/ci.yml](.github/workflows/ci.yml).

Snapshot: `main` at `5524664` (2026-12-18). Since the previous snapshot
(`7627491`, after [#16] through [#33]), ten PRs have merged on `main`, in
this order: [#34] (B5 phase P0, the community map privacy hardening), [#35]
(this file and [CHANGELOG.md](CHANGELOG.md) synced through [#33], docs
only), [#36] (P0 recorded and B5 added, docs only), [#37] (the first boot
log from a physical LILYGO T-SIM7080G-S3, docs only), [#38] (three bench
feature runs on that board, docs only), [#39] (the `bench-modem-test`
diagnostic, the BLDO1 1800 mV fix found by the PMU readback, and the first
modem log), [#40] (the live demo guide, docs only), [#41] (18- and
21-field `+CGNSINF` parsing and the outdoor GNSS fix log), [#42] (the JEPA
behavior research proposal, docs only), and [#43] (the root
[README.md](README.md) refresh, docs only). Every CI job is green on each
of the sixteen merge commits from `0f9bf2d` through `5524664` (four jobs
before [#28], five from `03568b5` on), and the first two scheduled
`vopr-nightly.yml` runs passed.

## Status legend

| Tag | Meaning |
| --- | --- |
| `Done (#N)` | Merged on `main` through PR #N, CI green on the merge commit. |
| `In review (#N)` | Open PR with CI green at its head. **Not on `main`.** None of its claims count as landed anywhere in this file. |
| `Next` | The next item to start in its track. |
| `Planned` | Scoped, with acceptance criteria, not started. |

An item becomes `Done` only when every acceptance criterion is backed by an
artifact on `main`: a file, a CI job that fails when the property breaks, or a
published measurement with its method. A PR description alone does not count.

## Trust model and verification matrix

What each layer of `main` (`5524664`) guarantees, and how we know.
"Enforced by construction" means a compiler, linter, or database constraint
rejects the violation before it can run. "Tested or simulated" means an
executable check exercises it; the column says whether that check runs in CI.
"Assumed or unverified" covers everything else.

| Layer | Enforced by construction | Tested or simulated | Assumed or unverified |
| --- | --- | --- | --- |
| **Firmware logic** (`tracker-core`, `storage`) | `#![no_std]`, no allocation; `unsafe_code = "forbid"`; `unwrap_used`, `expect_used`, `panic`, `indexing_slicing` and the rest of the panic family denied ([firmware/Cargo.toml](firmware/Cargo.toml)); `clippy -D warnings`. | CI `firmware-host`: unit, integration, and `proptest` property tests; power-loss replay at every flash write and erase over `SimNorFlash`; the 10-wake `host-sim` fault scenario; the 19-wake `host-sim e2e --mock` flow against an in-process model of the backend; since [#18], the M4 boot path (`tracker-core::boot`: `SleepMeta`, `RtcState::apply_boot`, the clock reconciliation with the RTC timer, panic recording and reset counting) in unit and property tests, and the 14-boot `host-sim` deep-sleep timeline over simulated RTC memory (an early button wake during an upload backoff, a crash loop that trips the breaker and recovers after the 900 s cooldown, an unannounced watchdog reset, a power loss); since [#22], power-loss replay of the multi-record `config` partition (configuration, provisioning record, CA certificate chunks and metadata, CA sync marker), the provisioning console, and a sleep sized by a config adopted in the same wake; since [#27], `storage::ota`: `OtaDataStore` (ESP-IDF's `otadata_crc32` and copy selection, the second copy winning a tie; `check_update_allowed` refusing an update while the running slot is unconfirmed; activation, confirmation, and rollback) and `OtaWriter` (the `0xE9` image magic check, and the SHA-256 checked on the stream and again on a full flash read-back), with power-loss replay at every `otadata` write and erase (`tests/ota_power_loss.rs`, 84 replays over seven `otadata` transitions, the bootloader's own included), and `host-sim`'s `tests/ota.rs`: a cellular OTA download over `SimModem` into the inactive slot, its confirmation, a forced rollback, a hang before the boot gate rolled back after the watchdog reset, an update refused while the running slot is unconfirmed, bad downloads that leave `otadata` untouched, and `RtcState`, the queue, and the config surviving watchdog and brown-out resets. `host-sim e2e --backend-url` ran the same flow against the Compose backend locally in [#13], **not in CI**. CI `vopr-e2e` (V4, [#23]): `host-sim vopr` drives the same stack against the real Compose backend through a seeded fault-injecting proxy (dropped, lost, delayed, reordered and duplicated uploads, `5xx`/`429` storms, owner config patches) and power cuts at flash operations in every tear mode, for 5 fixed seeds x 50 wakes on every PR, one re-run to compare trace hashes, and a direct `psql` row check; `vopr-nightly.yml` runs 30 random seeds x 60 wakes. `vopr-e2e` is green on `main` from [#26] (`178098a`) through `cf0e034`, and again on every merge commit from `0f9bf2d` through `5524664`. On `6edd88a` it failed before running, as did `backend-unit` and `backend-e2e`, because Docker Hub refused the image pulls (`429 Too Many Requests`, `authentication required`); locally against the mock, its five seeds give the same trace hashes at `6edd88a` as before, and so do the CI runs against the Compose backend on every merge commit from `0f9bf2d` through `5524664`, including those after the firmware changes of [#39] and [#41] ([CHANGELOG.md](CHANGELOG.md)). The first two scheduled `vopr-nightly.yml` runs on GitHub Actions (2026-12-17 at `0f9bf2d`, 2026-12-18 at `1ce51b9`) passed. On silicon, by hand, **not in CI**: the M4 boot path ran in three bench feature builds of `ec0a009` on a physical LILYGO T-SIM7080G-S3 on 2026-12-17 ([docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)), which recorded an unannounced watchdog reset as `0x0002`, tripped the breaker after three panics within 120 s, and reconciled the clock with the RTC timer across timer wakes and an early button wake. | That `SimNorFlash` matches real ESP32-S3 SPI flash behavior under power loss. That `OtaDataStore::simulate_bootloader_boot`, the host model of the ESP-IDF v5 bootloader with rollback enabled that the OTA power-loss and `host-sim` tests boot through ([#27]), matches the bootloader actually flashed (M6). That the CRC-protected `RtcState` and `SleepMeta` images survive real deep sleep in RTC slow memory over a long run: the board places them there since [#18], and the `bench-deep-sleep` build kept `RtcState` across six consecutive 5 s deep sleeps on a physical board with no CRC fallback ([docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)), but the 1,000-wake soak (M4) has not run. |
| **Firmware drivers and board** (`sim7080g`, `axp2101`, board crate) | RF exclusivity: a GNSS-to-cellular handover that skips `Idle` does not compile. Since [#13], neither does a `ModemSlot` variant that holds a modem in another state, nor starting GNSS on a modem taken out of the cellular slot. Four `compile_fail` doctests check this: 2 for RF exclusivity and 2 for `ModemSession` typestate preservation. DC1 (ESP32-S3 core rail) is not representable in `axp2101::ControllableRail`, and the guarded read-modify-write path only accepts a `Register` variant, of which there is none for DC1's voltage register (`0x82`). The board crate proves at compile time that esp-hal's async UART implements `sim7080g::Transport`. `src/board.rs` rejects invalid, duplicate, and reserved GPIOs at compile time. The board crate also has `unsafe_code = "forbid"`, so the RTC slow-memory images from [#18] are `[AtomicU8; N]` statics (esp-hal's `Persistable`), read and written without `unsafe`. Since [#27], feeding the 300 s RWDT wake ceiling takes `&mut Rwdt`, which `main` lends only to bench mode and the USB maintenance window (`AttendedWatchdogs`); `Watchdogs::feed`, which every other phase calls, never touches it, so a provisioned wake cannot feed the ceiling, by construction. `ModemSession::http_get_stream` reaches `Modem::http_get_with`, which exists only on a `CellularActive` modem, through the same typestate as an upload, so a download keeps RF exclusivity. Fixed in code rather than by the compiler, and tested on the host (next column): `OtaWriter::new` refuses to target the running slot before any flash access (`OtaError::TargetIsRunning`). | CI `firmware-host`, on the host only: the `sim7080g` AT/URC engine, typestate recovery, `+CGNSINF` parser (since [#41], both the 18-field compact layout a real SIM7080G sends, with HPA in field 16, and the 21-field full layout, with HPA in field 19, chosen by field count; the satellite gate falls back to satellites in view when satellites used is absent; unit and property tests replay the captured outdoor lines), LTE-M/NB-IoT attach and TLS 1.2/HTTPS command sequences against the fault-injecting `SimModem`, including the chunked `AT+SHREAD=<offset>,<len>` response reads; the single-fix encoder and the `POST /api/v1/telemetry/batch` envelope encoder against `serde_json`, property tests, and the shared protocol vectors ([#16]); the streaming `"config"` downlink extractor and its strict parser, also against every upload-response and config vector ([#16]); `ModemSession` (`PositionSource` and `TelemetryUplink` adapters) driving `run_wake_cycle` over `SimModem` ([#13]); `axp2101` register helpers, the guard that refuses DC1 enable-bit changes, and `init_t_sim7080g_s3` against `SimPmu`; the `axp2101` interrupt enable and write-1-to-clear helpers (`irq.rs`, [#18]) against `SimPmu`; since [#39], the read-only bring-up readback (`read_bringup_registers` and the `BringupReadback` decoders in `readback.rs`) against `SimPmu` and against the eight register bytes read from the real PMU, and the guard that refuses any BLDO1 voltage but 1800 mV (`0x0D`); `ModemSession::provision_ca_cert`, the CA certificate upload ([#22]), against `SimModem`; the streaming HTTPS `GET` from [#27] (`HttpMethod::Get`, `Modem::http_get_with` into a `DownloadSink`, `ModemSession::http_get_stream`) against `SimModem`, including a body above the caller's limit refused before it is read, a PDP drop mid-download, a modem hung mid-download, and a corrupted byte; the [`partitions.csv`](firmware/boards/lilygo-t-sim7080g-s3/partitions.csv) layout. The M1 through M6 on-target self-tests over `SimModem` and `SimPmu` are built into the Xtensa image; they passed in a manual bench boot of `ec0a009` on a physical LILYGO T-SIM7080G-S3 on 2026-12-17 ([docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md)), and again in every full boot of three bench feature builds of the same commit on the same board that day ([docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)), **not in CI**. Xtensa release build and the `espflash save-image` fit check: **local Docker only, not in CI**. | Everything on silicon beyond the bench runs made by hand on one board: four unprovisioned builds of `ec0a009`, and two `bench-modem-test` builds provisioned from flash (one from [#39]'s branch, one from `a575dc1`). The bench build of `ec0a009` without cargo features has booted on a real LILYGO T-SIM7080G-S3 ([docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md)): every M1-M6 self-test passed, the real AXP2101 (chip id `0x4a`) initialized and charged a Samsung 18650 from USB, the real SPI flash partitions mounted and the empty stores read back, and a console `reboot` kept `RtcState`. Three bench feature builds of the same commit then ran on the same board ([docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)): with `bench-wdt-test`, an induced hang was reset by the `TIMG0` MWDT (`TG0WDT_SYS_RST`, classified `CoreMwdt0`) and the next boot restored `RtcState` and counted the reset as `0x0002`; with `bench-panic-test`, bench mode ran 120 s past the 45 s phase watchdog, then three button panics within 120 s were each recorded in RTC memory (`0x371b`) and the next boot entered the 900 s timer-only boot-loop sleep; with `bench-deep-sleep`, seven consecutive wakes, six of them from 5 s deep sleeps, kept `RtcState` with no CRC fallback, timer wakes and one early `GPIO0` button wake were reconciled against the RTC timer, and the stack high-water mark was 42,192 B. A provisioned `bench-modem-test` build then ran a live diagnostic on the same board ([docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md)). It read back the eight AXP2101 bring-up registers before and after the modem session: every expected value matched, and BLDO1 read 1800 mV (`0x96 = 0x0d`), the SIM7080G level-shifter rail, not the 3300 mV that `axp2101` and `SimPmu` assumed (fixed since). It powered the real SIM7080G on and off gracefully, registered a Movistar Argentina SIM on LTE Cat-M1 (`722-07`, band 28) in 36.6 s, brought a PDP context up in 369 ms, and started the GNSS engine only after `AT+CFUN=0` (0 satellites indoors). A second run the same day, outdoors with the merged build (`a575dc1`), reported `bring-up baseline PASS` on both readbacks, registered in 1.7 s, activated the PDP context in 442 ms, and saw the first real GNSS fix (TTFF 28.0 s, 6 satellites in view, HPA from 35.8 m down to 15.9 m). It also showed that the SIM7080G sends an 18-field `+CGNSINF` line, not the 21-field one `parse_cgnsinf` read, so HPA was never parsed and the satellite gate never ran (fixed since: the field count picks the layout, and host tests replay the captured lines). That diagnostic runs its own AT loop: the `sim7080g::Modem` typestate and `ModemSession` have not driven the real modem, no data has crossed the PDP context, and there has been no HTTP/TLS `201` upload. That `SimModem` and `SimPmu` match the real SIM7080G and AXP2101 (AT timings, URC ordering, register behavior): the measured AT timings are far slower than `SimModem`'s zero-time defaults (registration 36.6 s and 1.7 s against 2 s virtual, a first GNSS fix after 28 s against one on the first poll), and `SimModem` still answers 21-field `+CGNSINF` lines; its defaults have not been updated yet. Those runs executed most of the board code from [#13], [#18], [#22], and [#27] at least once: the partition lookup and `esp-storage` (`src/flash.rs`), the real `init_t_sim7080g_s3()` and `SharedPmu`, the `UART1` and PWRKEY wiring (`src/modem_hw.rs`, driven by the diagnostic's own AT loop), provisioning read from the `config` partition (`src/provisioning.rs`), bench mode and the USB console's `reboot` (`src/main.rs`, `src/console_io.rs`), both watchdogs arming and the MWDT reset (`src/watchdog.rs`), the panic handler and the boot-loop sleep (`src/panic.rs`, `src/sleep.rs`), the RTC slow-memory images (`src/rtc_mem.rs`), deep-sleep entry with all four wake sources armed, the boot-time OTA inspection (`src/ota.rs`, always `app0` with no `otadata` entry), and the stack monitor (`src/stack.rs`). Board code that no run has executed: the provisioned wake loop (`src/main.rs`; every run ended in bench mode), and with it `ModemSession` and the `sim7080g::Modem` typestate on the real modem; the CA certificate sync to the modem (`src/ca_sync.rs`); build-time `INTERNET_OF_DOGS_*` provisioning, and every console command but `reboot`; `apply_ota_from_modem`, and `OtaBootGate` confirming or rejecting a new image (`src/ota.rs`); and the `bench-ota-rollback-test` feature. Not shown on silicon: that RTC slow memory survives 1,000 deep sleeps (the soak; six were run), that `GPIO6` (PMU IRQ) and `GPIO3` (modem RI) wake the board (armed before every sleep, never triggered), the end of the 900 s boot-loop sleep and the recovery after it (the board was put into download mode before it ended), and the deep-sleep current (power profiling); that the queue and the config survive a watchdog reset (both were empty in the `bench-wdt-test` run), the 300 s RWDT ceiling firing, and a bench supply sag resetting the board with `RtcState`, the queue, and the config intact; an OTA update or a rollback, and whether the bootloader espflash bundles is built with `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE` (without it, an image that hangs or panics before its boot gate is booted again instead of rolled back); flash encryption, which stays off; and the 72 h soak, with stack high-water marks from provisioned wakes (only bench paths were measured: 192 B on the breaker path, 42,192 B on a full bench wake). There has been no power-cut test on the real SPI flash. |
| **Backend** (Elixir/Phoenix + TimescaleDB + PostGIS, see [Track 2](#track-2-backend-backend-elixir-and-phoenix-on-the-beam--timescaledb--postgis)) | `mix compile --warnings-as-errors` (including the Elixir compiler's gradual type checks) and `mix format --check-formatted`. Schema constraints in [001_initial_schema.sql](backend/priv/migrations/001_initial_schema.sql): coordinate and `battery_pct` range checks, `radius_m > 0`, `PRIMARY KEY (device_id, recorded_at)` (the basis of `409` deduplication), foreign-key cascades. [003_device_config_auth_and_battery_alerts.sql](backend/priv/migrations/003_device_config_auth_and_battery_alerts.sql): `DeviceConfig` field bounds and cross-field `CHECK` constraints (live <= normal <= eco, normal <= stationary max, warm <= cold timeout), `token_hash` format, `tracking_mode` and `battery_tier` domains, `alert_type` check extended with the battery alerts. [004_owners_sessions_and_community_map.sql](backend/priv/migrations/004_owners_sessions_and_community_map.sql) ([#20]): `owners` (unique, trimmed, lowercased `email`; `display_name` of 1 to 60 characters), `owner_sessions` (`token_hash` as 64 lowercase hex characters, cascading from its owner), `devices.owner_id`, the `map_visibility` domain (`community`, `private`, `lost_only`), `approximate_location`, and range checks on the device's last position. Devices created before `004` keep `owner_id = NULL`: their collars can still upload, but every owner route treats them as nonexistent. [005_polygon_safe_zones.sql](backend/priv/migrations/005_polygon_safe_zones.sql) ([#29]): `safe_zones.shape` (`circle` or `polygon`), `boundary GEOGRAPHY(POLYGON, 4326)` with a partial GiST index, and `safe_zones_shape_fields_check`, which requires exactly the circle columns for a circle and exactly `boundary` for a polygon. [006_alert_deliveries_push_and_webhooks.sql](backend/priv/migrations/006_alert_deliveries_push_and_webhooks.sql) ([#32]): `push_subscriptions` (unique per owner and endpoint), `webhooks` (a secret of at least 32 characters), and the `alert_deliveries` outbox (`UNIQUE (alert_id, channel, target_id)`, `status` in `pending`, `delivered`, `dead_letter`), each cascading from its owner. [007_community_privacy_hardening.sql](backend/priv/migrations/007_community_privacy_hardening.sql) ([#34]): `map_visibility` defaults to `lost_only`; an explicit lost report (`is_lost`, `lost_since`, `lost_expires_at`, kept consistent by `devices_lost_state`); the materialized public projection (`community_lat`, `community_lng`, `community_location`, `community_recorded_at`, `community_is_lost`, `community_is_approximate`, `community_radius_m`), which `devices_community_projection_consistent` keeps all set or all empty, `devices_private_never_published` keeps empty for a `private` device, and `devices_lost_only_guard` keeps empty for a `lost_only` device that is not lost, with its own partial GiST index `idx_devices_published_location_gist` in place of `idx_devices_community_location_gist` on the real `last_location`; and `owners.community_handle` (`NULL`, or 1 to 40 trimmed characters). Fixed in code rather than by the compiler or a constraint, and unit-tested (next column): no passwords: owners sign in only with Google or Apple (since [#55] and its follow-ups), through the OpenID Connect code flow with PKCE, a single-use `state`, and id_tokens checked for their RS256 signature, issuer, audience, expiry, and nonce ([oauth.ex](backend/lib/internet_of_dogs/oauth.ex)); owner sessions as an HttpOnly `pt_session` cookie or `Authorization: Bearer pts_...`, of which only the SHA-256 is stored; `403` for a cookie-authenticated write whose `Origin` does not match its `Host`, and for any WebSocket upgrade with a mismatched `Origin`; with `APP_ENV=production`, the API refuses to start if `SECRET_KEY_BASE` is unset, shorter than 32 characters, or the development value ([#20]), if `DEMO_MODE=true` ([#25]), or (since [#55] and its follow-ups) without a Google or Apple provider, without an `https://` `PUBLIC_BASE_URL`, or with `DEV_AUTH_ENABLED=true` or an OIDC endpoint override; a polygon ring is validated twice before it is stored, in pure Elixir (`domain/polygon.ex`: closed, 4 to 256 entries, no repeated vertex, no self-intersection, non-zero area, less than 180 degrees of longitude, a ring across the antimeridian unwrapped first) and then by PostGIS (`ST_IsValid`, stored counter-clockwise, smaller than half the Earth), and either failure returns `400` ([#29]); an alert's deliveries are inserted in the same transaction as the alert (a transactional outbox); webhooks are signed with HMAC-SHA256 over the timestamp and body, and Web Push messages are encrypted per RFC 8291 (`aes128gcm`) and authorized with RFC 8292 VAPID ES256 JWTs, all through OTP `crypto` with no third-party NIF; delivery URLs must be `https://` unless `ALLOW_INSECURE_DELIVERY_URLS` is set (its default outside `APP_ENV=production`), carry no credentials or fragment, and are never redirected ([#32]); the community read path selects and filters only the `community_*` columns, so its SQL `LIMIT` never sees a real position (V1 in [research/location-privacy.md](research/location-privacy.md)); an approximate position is a static anchor within 150 m of the fix, keyed per owner and cell with `HMAC-SHA256(SECRET_KEY_BASE, "community-location-v1")`, with no time bucket; a fix that leaves the published state unchanged sends no WebSocket frame; Lost is reported only through `POST` and `DELETE /api/v1/devices/:id/lost` (24 h by default), and `tracking_mode = "live"` never changes what the community map shows; and the map names the owner only by the optional handle set with `PATCH /api/v1/auth/me` ([#34]). | CI `backend-unit`: ExUnit suite (`mix test --warnings-as-errors`, no database), including the shared protocol vectors (`protocol_vectors_test.exs`, V2, [#16]) and, as an auxiliary check, the 45,360-config grid against a hand-written port of the firmware's `DeviceConfig` rules. Since [#20] it also runs `router_test`, which needs no database: every owner route in a hand-written list returns `401` without a session, a collar `ptk_` token is not a session, a cookie write from another origin gets `403`, and the public routes stay public; since [#21] it also checks that `/api/v1/auth/demo-accounts` returns `404` outside `DEMO_MODE`. `config_test` covers the refusals of the production startup guard (the `SECRET_KEY_BASE` checks from [#20], `DEMO_MODE=true` from [#25], and the sign-in checks since [#55] and its follow-ups), and `session_token_test`, `community_test`, and `events_test` (`pubsub_test` before the Elixir cutover) cover session tokens, the community projection (since [#34]: static owner-keyed anchors within 150 m, repeated fixes in one cell converging to one anchor, change detection, lost reports and their expiry, and Live decoupled from Lost), and per-owner WebSocket filters. Since [#29], `polygon_test` and `safe_zone_test` cover ring validation and the circle and polygon payloads, and `geofence_test` runs a 240-trial seeded property test: random point sequences, with out-of-order and duplicate timestamps, over concave and antimeridian rings in both orientations must raise exactly the alerts of a reference model. Since [#32], `vapid_test`, `web_push_test` (including the RFC 8291 Appendix A vector), `webhook_test`, `push_subscription_test`, and `delivery_test` cover the signatures, the encryption, the retry, backoff and dead-letter rules, and, against an in-memory fake receiver, retries, a lost response, and each alert id processed once; `router_test` adds the 10 new owner routes. Since the B2 hardening follow-up, `router_test` and `route_auth_test` take the routes from the router's own table: each one is public or a collar upload (two short lists in `test/support/route_table.ex`) or must answer `401` without an owner session, so a route added without auth fails; `telemetry_controller_test` checks the collar routes through the ingestion transaction (a device without a stored token gets `401`, with or without a token) and the upload limit, `auth_rate_limit_test` the sign-in and account limits (`429` with `Retry-After`), and `cors_test` the CORS allowlist. CI `backend-e2e`: real Compose stack, migration checksums and schema checks (including the `004` tables and columns, the `005` columns, constraint and index, the `006` tables, indexes and unique key, and, since [#34], the `007` `lost_only` default, `community_handle`, the ten lost-report and projection columns, and the swapped GiST index), unauthenticated `GET` of `/api/v1/devices`, `/api/v1/community/pets`, and `/api/v1/auth/me` returning `401` before and after the API restart ([#20]), `/api/v1/auth/demo-accounts` returning `404` without `DEMO_MODE` ([#21]), [`simulate_collar.py`](backend/scripts/simulate_collar.py) `--verify-ws` (token provisioning and `401`/`403` checks, geofence exit and re-entry, Live-mode config piggybacked on upload responses, battery-tier alerts, `POST /api/v1/telemetry/batch`, safe-zone `PATCH`, alert `ack`, token rotation, WebSocket fan-out and per-device isolation; since [#20] also owner sign-in (registration and login until the password removal, development sessions since), `401` on REST and on the WebSocket handshake, a cross-origin cookie logout refused with `403`, a second owner getting `404` on 14 REST calls and the WebSocket of the first owner's device, and the community map rules; since [#29] also 13 invalid polygons refused with `400`, and a concave L and a ring across the antimeridian near Fiji, each submitted in both orientations, evaluated by PostGIS through exit, a late out-of-order point, and re-entry), [`simulate_community.py`](backend/scripts/simulate_community.py) `--verify` ([#21]: 5 owners and 10 pets; tenant isolation, visibility rules, the ~150 m approximation, and the Lost Pet transition, checked as every owner), [`verify_deliveries.py`](backend/scripts/verify_deliveries.py) ([#32]: a fake receiver on the runner checks webhook HMAC-SHA256 signatures and retries, VAPID and RFC 8291 Web Push and retries, each alert processed exactly once, a dead letter after the last attempt, a push subscription deleted after `410`, and tenant isolation of the new routes), [`privacy_probe.py`](backend/scripts/privacy_probe.py) `--verify` ([#34]: a victim, a Sybil, and an attacker account; T1a, byte-identical community responses whatever the victim's real fix; T1b, a `limit=1` binary search over boxes and circles that converges only to the published anchor; T5, `tracking_mode = live` publishing nothing; T6, new devices `lost_only`; T7, one frame for a pet resting in one cell), API restart idempotency followed by a new session that reads the devices back, and, since [#55], [`verify_oauth.py`](backend/scripts/verify_oauth.py) (Google and Apple sign-in against a fake OpenID provider). CI `vopr-e2e` (V4, [#23]): firmware-encoded batches against the same stack under seeded loss, delay, reordering and duplication: deduplication on `(device_id, recorded_at)`, `400` for future-dated points, stale points ignored by the geofence and battery tiers, `PATCH /config` interleaved with uploads, and a 10-round smoke test of `PATCH` racing `POST` under the device row lock. Since [#26], `host-sim` signs in as an owner for these calls. Against a live database, concurrent startup, legacy-database upgrade, and checksum-mismatch rejection were verified by hand in [#5], and the `002` to `003` upgrade in [#7], **not in CI** (the mismatch detection logic itself is unit-tested). | Rate limits (B2) count in the memory of one node and start over on a restart; a client that invents a token per upload gets a new counter each time (its uploads are refused, but each costs a device lookup), and reads and dashboard writes have no limit. The Elixir backend is dynamically typed: the compiler's gradual type checks and the unit tests stand in for static typing. The polygon property test ([#29]) runs over the pure Elixir `Polygon.contains?`, whose edges are straight lines in longitude and latitude, not over PostGIS `ST_Covers` on great-circle edges (near an edge the two can differ by centimetres); PostGIS is checked only on `simulate_collar.py`'s fixed shapes. Delivery URLs ([#32]) are not checked against private, loopback, or link-local addresses, so an owner can aim a webhook or push endpoint at hosts on the server's own network (server-side request forgery). Web Push has been exercised only against the fake receivers, never a real push service. Delivery is at least once, so a receiver that ignores the alert id can process an alert twice. Community map privacy beyond P0 (B5): no home privacy zone, Home Guard, hexagonal grid, or publication delay (P1), so a pet shared near home is still published within about 150 m of it; and no neighborhood roster, viewport scoping, freshness cutoff, or rate limit on community reads (P2). `privacy_probe.py` covers T1a, T1b, T5, T6, and T7 only; the 5 deliberately broken server builds that [#34] reports it caught were run by hand, not in CI. Behavior under load. Production deployment and TLS. Retention and compression. |
| **Web map** (`backend/priv/static/`: `index.html`, `styles.css`, `app.js`, `auth.js`, `community.js`, `api.js`, `dom.js`, `format.js`, `zone-editor.js`, `polygon.js`, `history.js`, `notify.js`, `manifest.webmanifest`) | Content Security Policy (a `<meta>` tag in `index.html`) limits scripts, styles, and images to the server, unpkg (Leaflet pinned with SRI), and the OSM tile server. | Since [#21], CI `backend-unit` fails if any file in `backend/priv/static/` contains `innerHTML`, `outerHTML`, or `insertAdjacentHTML` (before, a convention checked by a grep in [#7]). The CI grep covers only those three sinks; `eval` and inline handlers are left to the CSP, whose `script-src` allows neither. **No automated browser test in CI**, and no CI step requests `/` or the static assets (`backend-e2e` exercises the API and WebSockets only). [#7]'s 82 headless Chromium checks (1440, 1280, and 390 px) and [#21]'s 22 headless browser assertions ran locally, not in CI. Since [#29], the safe-zone editor draws polygons (`L.polygon`), and `polygon.js`, a DOM-free module that mirrors the server's ring rules, refuses an invalid shape in the browser before it is sent; the server checks it again. [#29] reports 31 fixtures run against `polygon.js` and 14 headless browser checks (Brave over CDP) of the editor, both run locally and neither checked in. Since [#34], the inspector has a **Report Lost** control (with a confirmation) and **Mark as Found**, separate from the private `Live` tracking mode; the account bar sets an optional **Community handle**; a new pet is `Lost only`; and another owner's pet is labeled with its name alone unless that owner set a handle. [#34] reports no browser check of these controls; the CI grep covers the new code. | Cross-browser behavior; accessibility. That `polygon.js` and the server agree on every ring: the two rule sets are kept in sync by hand. Offline behavior: there is a manifest but no service worker (F2, paused). Notifications with the tab closed: since [#32] the backend sends Web Push, but the page never subscribes (no service worker and no `PushManager` call; F2, paused). That sign-in, sign-out, session expiry, and the demo user switcher never show one owner's data to another in the browser: the API side is checked in CI, the UI side by no test. |
| **Collar-backend protocol** | One contract, [protocol/README.md](protocol/README.md), with golden vectors in `protocol/vectors/*.json` (V2, [#16]). Nothing is generated from it: Rust `TelemetryFix` / `DeviceConfig`, the `sim7080g` JSON encoders and `"config"` parser, and the backend's Elixir domain modules are still written by hand, in two languages, and tests hold both to the same vector files. | CI `firmware-host` (`cargo test`): the firmware encodes every single and batch request vector to the exact expected bytes; `ConfigExtractor` and `parse_device_config_json` read every upload-response and config vector; `DeviceConfig` bounds, defaults, validation and updates, battery thresholds and hysteresis, and the status classification are checked against the same files. CI `backend-unit` (`mix test`): the backend decodes and validates the same request bytes to the same values, agrees on every response's `config` (byte for byte where canonical), and checks the same bounds, rules, thresholds, battery alerts, and the status codes it emits. Changing a protocol constant on one side only fails that side's job; this was shown by hand for the maximum `stationary_radius_m` on each side in V2. [#13] aligned the batch envelope (`{"device_id", "points"}`). It then verified, locally, that real firmware-encoded batch requests and the piggybacked `"config"` responses work end to end against the Dockerized backend through `host-sim e2e` (19 wakes, 16/16 fixes reconciled). **That run is not in CI.** CI `firmware-host` runs `host-sim e2e --mock`, against an in-process model of the backend written on the firmware side. Since V4 ([#23]), CI `vopr-e2e` does run real firmware-encoded batches and the piggybacked `"config"` against the Compose backend, through seeded faults, and checks exactly-once storage, no fabricated rows, `config_version` monotonicity and bounded convergence, and one alert per real transition (green on `main` from [#26] through `cf0e034`, and from `0f9bf2d` through `5524664`; on `6edd88a` a Docker Hub pull failed before the job ran). Since V5 ([#28]), CI `formal-tla` runs TLC on [formal/InternetOfDogsProtocol.tla](formal/InternetOfDogsProtocol.tla), a model of one collar, a network that loses, duplicates, delays and reorders messages, and the backend. Within the bounds of `formal/InternetOfDogsProtocol.cfg` (189,295 distinct states), it checks every behavior for duplicate or fabricated rows, a discarded valid fix, a decreasing `config_version` and more than one alert per zone or battery transition, and, under stated fairness, that every fix is eventually stored (unless evicted or malformed) and the config converges. Eight variants, each with one guard of the code disabled, must be rejected with their expected violation, and gap 6 must still be reproduced ([formal/README.md](formal/README.md)). `formal-tla` is green on GitHub Actions on every merge commit from the [#28] merge commit `03568b5` through `5524664`; on `03568b5` it reproduced every locally measured count of distinct states and depth ([CHANGELOG.md](CHANGELOG.md)). | No CI job proves that a one-sided change fails (V3 automates the V2 demonstration). At-least-once upload plus deduplication under loss, duplication and reordering is model-checked by V5 ([#28]) only within its bounds (3 fixes, a 2-fix queue and batches, 2 messages in flight, one owner config change, one malformed fix), for one collar and one safe zone, with time abstracted away; beyond those bounds only V4's seeds ([#23]) test it. Its liveness results assume that faults eventually stop. The model matches the Rust and Elixir code only through a hand-maintained mapping table in [formal/README.md](formal/README.md): it is not refined against or generated from the code. Protocol versioning: none; deployed collars ignore unknown `config` keys, and nothing else is negotiated. |
| **RF, power, field** | n/a | By hand on one bench board, **not in CI** ([docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md)): two `bench-modem-test` runs on 2026-12-18 observed the AXP2101 bring-up registers, LTE Cat-M1 registration on one Movistar Argentina SIM (36.6 s indoors, 1.7 s outdoors), a PDP context activated and closed, the AT timings of boot, SIM, registration, PDP, and GNSS power, and one outdoor GNSS fix (TTFF 28.0 s). On 2026-12-21 a 34-minute untethered field walk on battery ([docs/hardware-field-walk.md](docs/hardware-field-walk.md)) ran the default provisioned image of `b87e796` in Live mode: the production `acquire_fix` took 9 fixes (HPA 3.5 to 8.3 m), and `ModemSession` uploaded all 9 over LTE Cat-M1 and HTTPS (TLS 1.2) to the production backend, each stored with `201`. No serial log was taken during the walk. On 2026-12-22 a wired `bench-at-trace` capture of the same production path ([docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md)) recorded the AT transcript and HTTP exchange of a `201` upload, its HTTP/TLS timings (`AT+SHCONN` 2.78 s, `AT+SHREQ` 718 ms, `AT+SHREAD` 77 ms), and the first `signal_rssi` stored from real silicon (-67 dBm). A [follow-up capture on 2026-12-23](docs/hardware-modem-upload-log.md#follow-up-capture-2026-12-23-post-atshconn-rssi-and-warm-live-cycles-on-silicon) ran the two driver changes that came out of it: `AT+CSQ` after `AT+SHCONN` gave -69 dBm on two fast attaches out of two, and one warm Live cycle had its first qualifying fix after 25.4 s. | Cellular attach beyond one SIM in one area, and roaming in the target region; HTTP/TLS timings beyond three uploads; TTFF beyond a few outdoor bench samples (28.0 s; 24.0 s, 56.8 s and 88.3 s with `AT+CGNSCOLD`, plus two cold starts without a fix in 90 s; one warm start, 25.4 s) and the 9 fixes of one walk (whose TTFF was not logged); current draw (including the M4 deep-sleep floor), battery life. All figures in [research/hardware-research.md](research/hardware-research.md) are datasheet-derived estimates, and [research/power-budget.md](research/power-budget.md) is a first-order model built from firmware constants, datasheets, vendor references, and engineering assumptions, with no hardware measurement behind it. |

### Current verification gaps

1. **Bench runs and one field walk on one physical board, nothing beyond
   them.** Until
   2026-12-17 every firmware claim on `main` came from host tests (including
   the host-to-backend `host-sim e2e` run) or a Docker cross-compile, as
   [#4], [#6], [#8], [#13], [#18], [#22], and [#27] each say. The first
   physical boot, the unprovisioned bench build of `ec0a009` on a real
   LILYGO T-SIM7080G-S3
   ([docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md)),
   passed every M1-M6 on-target self-test (over `SimModem`, `SimPmu`, and
   RAM flash), initialized the real AXP2101 (chip id `0x4a`), which then
   charged a Samsung 18650 from USB, mounted the real SPI flash partitions,
   and kept `RtcState` across a console `reboot`. The same day, three bench
   feature builds of the same commit ran on the same board
   ([docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)):
   `bench-wdt-test` showed the `TIMG0` MWDT resetting an induced hang
   (`TG0WDT_SYS_RST`, classified `CoreMwdt0`) with `RtcState` restored and
   the reset counted as `0x0002`; `bench-panic-test` ran 120 s past the
   45 s phase watchdog, then recorded three button panics (`0x371b`)
   within 120 s, after which the next boot entered the 900 s boot-loop
   sleep; and `bench-deep-sleep` ran seven consecutive wakes, six of them
   from 5 s deep sleeps, with `RtcState` kept and no CRC fallback, timer
   wakes and one early `GPIO0` button wake reconciled against the RTC
   timer, and a stack high-water mark of 42,192 B. On 2026-12-18 a
   provisioned `bench-modem-test` build on the same board
   ([docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md))
   read back the eight AXP2101 bring-up registers. Every expected value
   matched, and BLDO1 read 1800 mV, not the 3300 mV the firmware assumed
   (fixed since). The same run powered the real SIM7080G on and off,
   registered a Movistar Argentina SIM on LTE Cat-M1 (`722-07`, band 28, in
   36.6 s), activated and closed a PDP context, and started the GNSS engine
   with cellular RF off (0 satellites indoors). A second run that day,
   outdoors with the merged build (`a575dc1`), reported `bring-up baseline
   PASS` before and after the modem session, registered in 1.7 s, and saw
   the first real GNSS fix (TTFF 28.0 s, 6 satellites in view, HPA down to
   15.9 m). It showed that the SIM7080G sends an 18-field `+CGNSINF` line,
   not the 21-field one the parser read (fixed since). On 2026-12-21 the
   same board ran the default provisioned image of `b87e796` untethered,
   on battery, for a 34-minute walk in Live mode against the production
   backend ([docs/hardware-field-walk.md](docs/hardware-field-walk.md)).
   The production wake loop, `sim7080g::Modem`'s `acquire_fix`, and
   `ModemSession` took 9 fixes (HPA 3.5 to 8.3 m) and uploaded all 9 over
   the PDP context with HTTPS (TLS 1.2), each stored with `201` 7 to 9 s
   after it was taken, with a `config v2` adopted over the air kept across
   every deep sleep and a clean recovery after about 20 minutes indoors.
   No serial log was taken, so the walk's figures come from the stored
   telemetry rows. It found three gaps, fixed on host since: a 45 s warm
   GNSS timeout too short after the modem supply is cut for deep sleep
   (75 s now), a Live cadence of 71 to 86 s instead of 30 s (a Live collar
   now keeps its modem warm between cycles), and a `NULL` `signal_rssi` on
   every fix (the uplink now reads `AT+CSQ` after PDP activation and stamps
   it). On 2026-12-22 a wired capture with `bench-at-trace`
   ([docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md))
   recorded the AT transcript, the HTTP exchange and the HTTP/TLS timings
   of a `201` upload, and confirmed the third fix (`+CSQ: 23,99`, stored as
   -67 dBm). It also showed why the second one did not work: the stalled
   `+CGNSXTRA: -2` survives `AT+CGNSCOLD` and a modem power cycle, so
   `start_gnss` cold-started the warm cycle too. The driver now prepares the
   GNSS engine once per modem power-on, and asks `AT+CSQ` again after
   `AT+SHCONN` when the attach got no answer. A follow-up capture on
   2026-12-23 (same file) ran both: `AT+CSQ` read -69 dBm after
   `AT+SHCONN` on two fast attaches out of two, and a warm Live cycle had
   its first qualifying fix after 25.4 s, against 69.0 s and 89.3 s for the
   two cold starts that got one. It also showed the modem repeating the
   previous fix after a quick GNSS restart, which the driver does not guard
   against yet. Still not run on hardware: a second, untethered walk that
   measures the Live cadence with uploads and its battery draw, power cuts
   during flash writes, the 1,000-wake
   soak, a `GPIO6` (PMU IRQ) or `GPIO3`
   (modem RI) wake, the end of the 900 s boot-loop sleep and the recovery
   after it, the queue and config across a watchdog reset (both were
   empty), the 300 s RWDT ceiling firing, any provisioning over the USB
   console (only `reboot` was used), any brown-out reset, any OTA update or
   rollback, any power measurement, the 72 h soak, and any field run beyond
   that one walk.
2. **Closed by V2 ([#16]): the protocol contract was duplicated by hand.**
   (The number is kept so references to later gaps stay valid.)
   `tracker-core` and `sim7080g` (Rust) and the backend's domain
   modules each defined the telemetry shape, `DeviceConfig` bounds, battery
   thresholds, and status-code semantics.
   - **What [#13] fixed:** the batch-envelope divergence that [#8] had left on
     `main`. `sim7080g::encode_telemetry_batch_json` now emits the
     `{"device_id": ..., "points": [...]}` envelope that
     `POST /api/v1/telemetry/batch` (from [#7]) expects. `host-sim e2e`
     verified real firmware-encoded requests and piggybacked `"config"`
     responses against the Dockerized backend, but only locally.
   - **What V2 closed:** before [#16], nothing in CI prevented the next
     drift: CI runs `host-sim e2e` only against the in-process mock, which is
     a firmware-side model of the backend, and backend CI uses the Python
     simulator. V2 made [protocol/README.md](protocol/README.md) and the
     vectors in `protocol/vectors/` the single definition: both `cargo test`
     and `mix test` read them, one vector pins the envelope (and the
     backend rejects the old bare array), and [#7]'s 45,360-config grid,
     which compares the backend validator against a hand-written copy
     of `DeviceConfig::validate` and so cannot detect a change on the Rust
     side, remains only as an auxiliary check.
   - **Still open, under other gaps:** no CI job yet proves that a one-sided
     change fails (gap 5, V3). (The upload protocol's missing formal model,
     gap 7, is closed by V5, [#28].)
3. **The Xtensa build is not in CI.** `firmware-host` runs
   [check-host.sh](firmware/scripts/check-host.sh) only. The board crate is
   `rustfmt`-checked but never built or `clippy`-checked in CI, and the `app0`
   sizes in [CHANGELOG.md](CHANGELOG.md) come from local Docker builds reported
   in PR descriptions. Fixed by V1.
4. **CI toolchains are not hermetic.** `firmware-host` installs
   `dtolnay/rust-toolchain@stable`, a moving target, while the crates declare
   `rust-version = "1.95"` and the Xtensa image is pinned to 1.95, so the
   declared minimum is never tested. The database image
   (`timescale/timescaledb-ha:pg17-all` in
   [backend/docker-compose.yml](backend/docker-compose.yml)) is a floating
   tag, so the TimescaleDB and PostGIS versions reported in [#2] are not
   pinned. There is no single root entrypoint: each component has its own
   scripts. Fixed by V1.
5. **No proof that the checks catch regressions.** The firmware lint policy was
   verified once, by hand, by injecting `unwrap()`, slice indexing, and `unsafe`
   into scratch copies ([firmware/README.md](firmware/README.md), "Robustness
   policy"). No CI job shows that the typestate, the DC1 write guard, PostGIS
   predicates, geofence ordering rules, hysteresis thresholds, or the collar
   token check are guarded by a test that would fail. Fixed by V3.
6. **Closed by V4 ([#23]) on the host: there was no seeded, fault-injecting
   end-to-end run against the real backend in CI.** (The number is kept so
   references to later gaps stay valid.)
   - **What existed:** [#13] added `host-sim e2e --backend-url`. It drives
     the real `tracker-core`, `storage`, and `sim7080g` code (over `SimModem`)
     against the real backend and TimescaleDB, through a scripted
     sequence of faults. It ran locally against the Dockerized backend in
     [#13] (19 wakes, 16/16 fixes reconciled). `host-sim e2e --mock` runs in
     CI, against an in-process model of the backend.
   - **What V4 closed:** `host-sim vopr` runs the same firmware stack through
     a seeded, deterministic workload and a fault-injecting proxy in
     front of the real backend. CI job `vopr-e2e` runs 5 fixed seeds (one per
     fault profile) x 50 wakes on every PR, re-runs the first seed to compare
     trace hashes, and checks the database with `psql`;
     `.github/workflows/vopr-nightly.yml` runs 30 random seeds x 60 wakes.
     A failure prints its seed and replay command.
     [firmware/README.md](firmware/README.md) ("Deterministic fault
     simulation") lists the faults and invariants. `vopr-e2e` is green on
     `main` from [#26] (`178098a`) through `cf0e034`. On `5f8f646` ([#23])
     and `a73fef9` ([#22]) it failed with `401` on `POST /api/v1/devices`,
     because [#20], merged while [#23] was in review, put that route behind
     an owner session; [#26] made `host-sim` sign in as an owner. On
     `6edd88a` ([#27]) it failed again, but before any step of the
     simulation ran: Docker Hub refused the pull of
     `timescale/timescaledb-ha:pg17-all` (`authentication required`), the
     same registry failure, not a test failure, that stopped
     `backend-unit` and `backend-e2e` on that commit. It is green again on
     every merge commit from `0f9bf2d` through `5524664`.
   - **Still open:** an end-to-end run on physical hardware (gap 1, the M3
     hardware half): VOPR still bridges the modem's HTTP to the host, and
     uses `SimNorFlash` and byte images for flash and RTC memory. Inside the
     hashed trace, config patches are interleaved with uploads in a fixed
     order; only a separate 10-round smoke test races them concurrently.
     Backend E2E in CI (`backend-e2e`) still uses the Python simulator.
   - **Firmware finding from V4, fixed since:** with
     `max_batches_per_wake = 1`, or in the Critical tier (one request per
     wake), a malformed fix in the oldest batch stalled the queue for as long
     as the setting or the tier lasted. `tracker-core::cycle::flush_queue`
     isolates a rejected batch one fix at a time only within a wake, so
     every wake re-sent the same full batch and got `400` again. Up to 8
     isolation requests per wake no longer count against the limit, and
     VOPR's generated patches cover `max_batches_per_wake` 1 to 6. The V5
     model ([#28]) does not follow the fix yet:
     `formal/gaps/gap6_one_request_per_wake.cfg` still describes the old
     firmware and must violate `EventuallyStored`.
7. **Closed by V5 ([#28]): there was no formal model of the upload
   protocol.** (The number is kept so references to later gaps stay valid.)
   - **What existed:** at-least-once delivery, `409` deduplication, config
     piggybacking, and alert non-duplication were tested on examples (the
     10-wake `host-sim` scenario, the 19-wake `host-sim e2e` flow, 15 stored
     points in `simulate_collar.py`) and, since V4 ([#23]), on seeded random
     runs, but not model-checked.
   - **What V5 closed:** [formal/InternetOfDogsProtocol.tla](formal/InternetOfDogsProtocol.tla)
     models the collar, a lossy, duplicating and reordering network, and the
     backend. CI job `formal-tla` has TLC check every behavior within the
     bounds of `formal/InternetOfDogsProtocol.cfg` against the invariants (no
     duplicate or fabricated rows, no valid fix discarded, a monotonic
     `config_version`, at most one alert per transition) and, under the
     fairness assumptions F1-F8, eventual storage and config convergence.
     Eight variants in `formal/broken/`, one guard disabled each, must be
     rejected, so the checks cannot pass vacuously.
     [formal/README.md](formal/README.md) has the bounds, the assumptions and
     a table mapping every spec action to the code.
   - **Still open:** the results hold only within the bounded state space (3
     fixes, a 2-fix queue and batches, 2 messages in flight, one owner config
     change, one malformed fix), for a single device and a single safe zone,
     and liveness assumes that faults eventually stop. The model-to-code
     mapping is maintained by hand: nothing fails when the code changes and
     the model does not.
8. **Closed by B2: owner authentication, tenant isolation, and the rest of
   B2's hardening exist.** (The number is kept so references to later gaps
   stay valid.)
   - **What [#20], [#21], and [#25] fixed:** before [#20], every dashboard
     REST route and both WebSocket routes were open to anyone who could
     reach the server. Now each of them requires an owner session (the
     HttpOnly `pt_session` cookie or `Authorization: Bearer pts_...`) and
     returns `401` without one. Every `/api/v1/devices/:id...` route answers
     another owner's device exactly like a missing one (`404`),
     `GET /api/v1/devices` lists only the caller's devices, and `/api/v1/ws`
     delivers only the caller's device events plus other owners' community
     map events. [#21] added the sign-in screen and the `401` handling in the
     web map. With `APP_ENV=production`, `config.check_production` refuses to
     start the API with an insecure `SECRET_KEY_BASE` ([#20]) or with
     `DEMO_MODE=true` ([#25]), and `config_test` covers both refusals.
     [#55] and its follow-ups replaced password sign-in with Sign in with
     Google and Apple (OpenID Connect with PKCE): the server stores no
     credentials, `POST /api/v1/auth/register` and `/login` are gone, and
     production also refuses to start without a provider, with a
     non-`https://` `PUBLIC_BASE_URL`, or with the development sign-in
     (`DEV_AUTH_ENABLED`) on ([docs/oauth-setup.md](docs/oauth-setup.md)).
   - **What the B2 hardening follow-up fixed:** uploads are limited per
     collar token, and sign-in and account requests per address and owner
     (`429` with `Retry-After`); CORS has an explicit allowlist
     (`CORS_ALLOWED_ORIGINS`), empty by default; and devices created before
     migration `003` get `401` until their token is rotated.
   - **Still open:** devices created before `004` have no owner, so every
     owner route hides them (`404`), with no claim flow other than SQL. Reads
     and dashboard writes have no rate limit; the community reads are B5's
     (P2).

   [backend/README.md](backend/README.md) states the current behavior.
9. **Almost no field data.** Battery life, PSM current, TTFF, and coverage
   are estimates (one outdoor bench fix with a 28.0 s TTFF,
   [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md),
   is a single sample; first-order model:
   [research/power-budget.md](research/power-budget.md)). The only field
   data is one 34-minute walk on 2026-12-21
   ([docs/hardware-field-walk.md](docs/hardware-field-walk.md)): one
   board, one SIM, one carrier, one area, no serial log, and no power
   profiler. It gives 9 fixes uploaded out of 9 (HPA 3.5 to 8.3 m), an
   interval between Live fixes of 71 to 86 s outdoors (configured: 30 s),
   a fuel-gauge battery drop from 92 % to 90 %, and a time to fix after a
   deep sleep estimated at 33 to 48 s from those intervals, not logged.
   Of the fixes it prompted, `signal_rssi` on uploaded fixes and one warm
   Live start (25.4 s to a qualifying fix) have been confirmed in two wired
   captures
   ([docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md)).
   The 75 s warm timeout and the warm modem in Live mode have not been
   measured on a second walk, and the battery cost of the warm Live wait is
   unknown. The chosen board's
   SIM7080G supports LTE-M/NB-IoT only, which
   [research/hardware-research.md](research/hardware-research.md) (section 2, regional
   coverage caveat) flags as uneven in Latin America.
   [research/COMPARISONS.md](research/COMPARISONS.md) compares vendor claims
   and defines the head-to-head trial protocol, but nothing has been measured
   against a commercial tracker. Fixed by H1 and H3.

## Roadmap by track

Every `Next` and `Planned` item lists acceptance criteria. Paths written as
code in those items (for example `scripts/bug_injection_test.sh`) do not
exist yet; they name the artifact the item must produce.

### Track 0: Verification, single source of truth, reproducibility

This track is the engineering spine: every later milestone's acceptance
criteria assume one command per check (V1), one protocol definition (V2), and
checks that are proven to fail when they should (V3).

#### V0: CI baseline and versioned migrations. `Done (#5)`

Three CI jobs (`backend-unit`, `backend-e2e`, `firmware-host`) on every PR to
`main` and every push to it. A transactional, checksum-verified migration
runner replaces the first-boot schema script. See [CHANGELOG.md](CHANGELOG.md).

#### V1: Unified root `Makefile` and hermetic toolchains. `Next`

Scope: one entrypoint for every check, and the same toolchain versions locally
and in CI.

Acceptance criteria:

- A root `Makefile` with targets `test` (backend unit plus firmware host),
  `e2e` (Compose stack, schema checks, simulator, restart idempotency, as in
  `backend-e2e` today), `firmware` (Xtensa release image), and `all`. `make help`
  lists them. Each target calls the existing scripts
  ([check-host.sh](firmware/scripts/check-host.sh),
  `firmware/scripts/build-esp32s3.sh`, the Dockerfile `test` stage), so no
  logic is duplicated.
- Every CI job runs `make <target>`, so a local run and a CI run are the same
  command.
- A new CI job, `firmware-xtensa`, runs `make firmware`, fails if
  `espflash save-image` fails (the image no longer fits `app0`), uploads
  `build-report.txt` as an artifact, and prints `app0` usage in bytes and
  percent in the job summary. This closes gap 3.
- Firmware host CI is pinned to the toolchain the crates declare
  (`rust-version = "1.95"`), through `rust-toolchain.toml` or the pinned
  `idf-rust` image, instead of `dtolnay/rust-toolchain@stable`. A
  latest-stable build may run as a separate, non-blocking job. The database
  image in `backend/docker-compose.yml` is pinned by digest, and `backend-e2e`
  checks the `timescaledb` and `postgis` extension versions. This closes
  gap 4.
- Nix is evaluated, with one of two outcomes: a `flake.nix` dev shell whose
  `cargo`, Elixir, Erlang, and Python versions match the pinned Docker images,
  checked in CI with `nix flake check`; or a short decision record in `docs/`
  explaining why the pinned Docker images stay the only toolchain source.
  Either outcome closes this item.
- On a clean `ubuntu-latest` runner with only Docker and `make`, `make all`
  passes (this is the CI job itself).

#### V2: Single source of truth for the protocol. `Done (#16)`

Delivered by [protocol/README.md](protocol/README.md) and six vector files in
`protocol/vectors/`, checked by `firmware/crates/tracker-core/tests/protocol_vectors.rs`,
`firmware/crates/sim7080g/tests/protocol_vectors.rs` (CI `firmware-host`),
and the backend's
`backend/test/internet_of_dogs/protocol_vectors_test.exs` (CI `backend-unit`,
whose Docker build context is now the repository root so the test stage can
read the vectors). Test counts are in
[CHANGELOG.md](CHANGELOG.md). One criterion is met only in part: it asks for
a V3 mutant, and V3 does not exist yet, so the one-sided change to the
maximum `stationary_radius_m` was shown failing by hand on each side (the
commands are in [#16]) and is added to V3's mutant list below.

Scope: a `protocol/` directory holding the collar-backend contract: a spec
(`protocol/README.md`) and golden test vectors (`protocol/vectors/*.json`)
covering single and batch telemetry requests, upload responses including the
piggybacked `config`, the status-code to `UploadOutcome` mapping, `DeviceConfig`
bounds and cross-field rules, and battery tier thresholds.

Acceptance criteria:

- `cargo test` and `mix test` both read the same vector files from
  `protocol/vectors/`. The firmware encodes each request vector and compares it
  with the expected JSON; the backend decodes the same bytes and checks the
  same parsed values. Response and config vectors are checked the other way
  around.
- Vectors cover every `DeviceConfig` bound at `min`, `max`, `min - 1`, and
  `max + 1`, and each cross-field rule; every battery tier transition at the
  10/15/20/25 % thresholds; every row of the firmware's status classification
  table ([firmware/README.md](firmware/README.md), "Wake cycle"); batches of
  one point, of the maximum size, with partial duplicates, and with only
  duplicates; optional fields both absent and `null`.
- The batch envelope that [#13] aligned by hand (gap 2) is pinned by vectors,
  the firmware batch encoder and the backend batch decoder both pass them,
  and [firmware/README.md](firmware/README.md) and
  [backend/README.md](backend/README.md) describe the same batch format.
- Changing a protocol constant on only one side (for example, the maximum
  `stationary_radius_m`) fails CI. This is shown by a V3 mutant.
- [#7]'s hand-written backend copy of `DeviceConfig::validate` is either
  replaced by vector-driven tests or kept only as an extra check alongside
  them.

#### V3: Fail-closed bug-injection gate in CI. `Planned`

Scope: automate what [firmware/README.md](firmware/README.md) records as a
one-off manual check, and extend it to the backend.

Acceptance criteria:

- `scripts/bug_injection_test.sh` applies each mutant from a checked-in list
  to a scratch copy of the tree, runs the check that should catch it, and
  requires that check to fail. The script exits non-zero if any mutant
  survives, and also if the unmodified tree fails (sanity baseline).
- Firmware mutants include, at minimum: `unwrap()` and slice indexing in a
  portable crate; an `unsafe` block; a direct `GnssActive` to `CellularActive`
  transition; a `Dc1` variant in `ControllableRail`; removal of the
  `axp2101` guard that refuses DC1 enable-bit changes; an off-by-one battery
  tier threshold; removal of the `RtcState` CRC check; a backoff that can
  return 0.
- Backend mutants include, at minimum: swapped `ST_MakePoint` arguments;
  `ST_DWithin` replaced by a strict inequality at the radius boundary; removal
  of `FOR NO KEY UPDATE`; removal of the geofence rule that ignores older
  points; disabled migration checksum comparison; a bypassed collar token
  check (a device with a stored token accepts a missing or wrong token); an
  off-by-one `low_battery` or `critical_battery` alert threshold.
- Protocol mutants (from V2, [#16]): the maximum `stationary_radius_m`
  changed only in `tracker-core::config::bounds`, and only in
  `backend/lib/internet_of_dogs/domain/device_config.ex`; each must fail its
  side's `protocol_vectors` tests.
- If no existing check catches a mutant, the PR that adds the mutant also adds
  the check.
- Runs as CI job `bug-injection` on every PR that touches `firmware/` or
  `backend/`. The job summary lists each mutant and the check that caught it,
  and records the job's runtime.

#### V4: Deterministic end-to-end fault simulation. `Done (#23)`

Delivered by `host-sim vopr` (`firmware/tools/host-sim/src/vopr/`, described
in [firmware/README.md](firmware/README.md), "Deterministic fault
simulation"), its mock-backend tests in
`firmware/tools/host-sim/tests/vopr_mock.rs` (CI `firmware-host`), CI job
`vopr-e2e` in [.github/workflows/ci.yml](.github/workflows/ci.yml) (5 fixed
seeds, one per fault profile, x 50 wakes against the Compose backend, a
re-run of the first seed that must reproduce its trace hash, the concurrency
smoke test, and a `psql` check of the exact row and device counts, duplicate
`(device_id, recorded_at)` keys and future-dated rows), and
[.github/workflows/vopr-nightly.yml](.github/workflows/vopr-nightly.yml) (30
random seeds x 60 wakes daily at 04:00 UTC; a manual run can replay one
seed). Test counts and the live measurements are in
[CHANGELOG.md](CHANGELOG.md). Before [#23] merged, neither workflow had run
on GitHub Actions: their steps were run locally against an isolated Compose
project. On `main`, `vopr-e2e` first ran on the merge commit `5f8f646` and
failed with `401` (gap 6) until [#26] (`178098a`) gave `host-sim` an owner
session, so V4's criteria are backed by a green CI run from `178098a` on, not
on `5f8f646`. `vopr-e2e` is green on `178098a`, `4aaaf5d`, and `cf0e034`. On
`6edd88a` it failed before the simulation ran, on a Docker Hub image pull
(gap 6); it is green again on every merge commit from `0f9bf2d` through
`5524664`. The first two scheduled `vopr-nightly.yml` runs (2026-12-17 at
`0f9bf2d`, 2026-12-18 at `1ce51b9`) passed. Three criteria are met with a
caveat:

- `PATCH /api/v1/devices/:id/config` "running concurrently with uploads":
  inside the deterministic run the proxy patches the configuration right
  before forwarding an upload or between two batches of one wake, in an
  order fixed by the seed. Truly concurrent `PATCH` and `POST` requests run
  only in the separate 10-round smoke test (`--concurrency-check`), which
  is not part of the trace hash.
- The invariants are checked per device through the backend's
  `GET /history`, `GET /alerts` and `GET /config`. CI also queries the
  database directly, but only for totals: row and device counts,
  duplicates, and future-dated rows.
- "Reaches the backend's latest within a bounded number of wakes": the
  bound is computed per run from the queue length, `max_batches_per_wake`
  and the malformed fixes still queued (`6 + ceil(queued /
  (4 x max_batches - 1)) + 8 x malformed`). It starts at the first
  recovery wake that is not waiting out an upload backoff, with a hard cap
  of 300 recovery wakes.

V4 also found a firmware liveness gap (gap 6, fixed since): with one upload
request per wake, a malformed fix at the head of the queue was never isolated.

Scope: a seeded, deterministic simulator in the style of TigerBeetle's VOPR.
It drives the real `tracker-core::run_wake_cycle` and `storage` code over
`SimNorFlash`, with a `TelemetryUplink` that makes real HTTP requests to the
Compose backend through a seeded fault-injecting proxy.

Acceptance criteria:

- Seeded faults: dropped requests; responses lost after the backend has
  committed (the `504` case in the `host-sim` scenario); `5xx` and `429`
  storms; power cuts at arbitrary flash operations; delayed and reordered
  delivery; `PATCH /api/v1/devices/:id/config` running concurrently with
  uploads.
- After each run, these invariants are checked against the database: every fix
  that was durably queued on flash, and not evicted or dropped as malformed
  with a recorded count, appears exactly once in `telemetry`; no row appears
  that was never queued; the collar's applied `config_version` never decreases
  and reaches the backend's latest within a bounded number of wakes after
  faults stop; each real zone or battery tier transition produces exactly one
  alert.
- The same seed produces the same trace: two runs with one seed produce equal
  trace hashes.
- CI runs a fixed seed set on every PR and a batch of random seeds nightly. A
  failure prints the seed and the command that replays it.

#### V5: Formal protocol verification. `Done (#28)`

Delivered by [formal/InternetOfDogsProtocol.tla](formal/InternetOfDogsProtocol.tla),
its main TLC configuration `formal/InternetOfDogsProtocol.cfg`, eight broken
variants in `formal/broken/`, the gap 6 reproduction in `formal/gaps/`,
`formal/scripts/check.sh`, `formal/Dockerfile` (Eclipse Temurin 21 and
`tla2tools.jar` v1.7.4, SHA-256 pinned), CI job `formal-tla` in
[.github/workflows/ci.yml](.github/workflows/ci.yml) (the summary goes to the
job summary), and [formal/README.md](formal/README.md) (bounds, fairness
assumptions F1-F8, the spec-action-to-code table, limitations). Measured
locally in Docker (`TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)`): the
main model passes with 189,295 distinct states (907,502 generated), state
graph depth 31, in 12.2 s; all 8 broken variants are rejected with exactly
their expected violation; the gap 6 reproduction still violates
`EventuallyStored`; the whole check takes 62.5 s. TLC v1.7.4 does not name
a violated temporal property, so each temporal variant and the gap
configuration check only the property they must break, and `check.sh`
enforces that. The per-variant counts are
in [CHANGELOG.md](CHANGELOG.md). `formal-tla` first ran on GitHub Actions on
the merge commit `03568b5`, green, with the same distinct states and depth
for every configuration as the local run (408.4 s in all on the runner),
and it is green on every merge commit since. Four criteria are met with a
caveat:

- "Checked liveness, under stated fairness": the fairness includes F8,
  `FaultsEventuallyStop`, which assumes that faults eventually stop
  altogether. That is stronger than per-message fair-lossy links, and keeps
  TLC to weak fairness.
- "TLC runs in CI with a checked-in `.cfg` that bounds queue length and
  in-flight messages": the results hold only within those bounds (3 fixes, a
  2-fix queue and batches, 2 messages in flight, one owner config change, one
  malformed fix), for one collar and one safe zone. `max_batches_per_wake` is
  a constant (2 in the main model); the Critical tier's 1 is checked only by
  the gap configuration.
- "Each invariant has a deliberately broken variant": each of the 8 variants
  disables one guard of the code and breaks one checked property
  (`NoDuplicateTelemetry`, `NoFabricatedTelemetry`, `NoValidFixDiscarded`,
  `ConfigVersionMonotonic`, `GeofenceAlertIntegrity`,
  `BatteryAlertIntegrity`, `EventuallyStored`, `ConfigConverges`). `TypeOK`,
  `ConfigVersionNeverDecreases` (the step form of `ConfigVersionMonotonic`)
  and `SettledIsStable` (a lemma for `EventuallyStored`) have no variant of
  their own.
- "A table maps spec actions to code": it is maintained by hand and reviewed
  by people; the model is not refined against or generated from the Rust and
  backend code (Elixir since the cutover), so nothing fails when the code
  drifts from it.

V5 also reproduces gap 6 formally, as the firmware was before the fix: with one
request per wake and every guard enabled, TLC finds a behavior in which a valid
fix is never stored.

Acceptance criteria:

- A TLA+ spec (`formal/`) models the collar (queue, backoff, `config_version`),
  a lossy and reordering network, and the backend (deduplication on
  `(device_id, recorded_at)`, geofence and battery alert state).
- Checked invariants: no duplicate telemetry rows; `config_version` is
  monotonic on the collar; at most one alert per transition. Checked liveness,
  under stated fairness: every fix that is neither evicted nor dropped as
  malformed is eventually stored; config converges.
- TLC runs in CI with a checked-in `.cfg` that bounds queue length and
  in-flight messages. The job fails on any violation and reports the number of
  distinct states explored.
- Each invariant has a deliberately broken variant (for example, deduplication
  removed) that TLC rejects, so the spec cannot pass vacuously.
- A table maps spec actions to code (`run_wake_cycle` steps in `tracker-core`,
  the backend's `backend/lib/internet_of_dogs/ingest.ex`).

### Track 1: Firmware (`firmware/`, Rust `#![no_std]` on LILYGO T-SIM7080G-S3)

Detailed scope for each milestone is in the roadmap table of
[firmware/README.md](firmware/README.md). This track adds acceptance criteria.

#### M0: Workspace, portable crates, board map, Dockerized Xtensa build. `Done (#4)`

#### M1: Wake-cycle controller and power-loss-safe storage, hardware-agnostic. `Done (#6)`

#### M2: SIM7080G and AXP2101 drivers, verified against simulators. `Done (#8)`

Verified on the host and against `SimModem` and `SimPmu` only when it
merged. [#8] pulled cellular attach and HTTPS forward from M3 and left all
hardware wiring to M3. See [CHANGELOG.md](CHANGELOG.md). Since then, parts of
both drivers have run on one bench board, by hand and not in CI (M3 below):
`init_t_sim7080g_s3` on the real AXP2101, whose registers [#39]'s readback
found as expected except for the BLDO1 voltage the crate assumed, and
`parse_csq` and `parse_cgnsinf` on real SIM7080G output, which showed the
18-field `+CGNSINF` layout fixed in [#41]. The `Modem` typestate and its
attach and HTTPS sequences have driven the real modem since
([docs/hardware-field-walk.md](docs/hardware-field-walk.md), and with an AT
transcript in
[docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md)).

#### M3: Uplink against the real backend, first physical board bring-up. `Next`

Status: the software and ESP32-S3 wiring work landed in [#13]:

- batched uploads to `POST /api/v1/telemetry/batch`, and the streaming
  `"config"` downlink;
- `ModemSession`;
- `esp-storage` on the flash partitions;
- the real `UART1`, PMU, and PWRKEY wiring;
- build-time provisioning;
- `host-sim e2e`, which passed locally against Compose and runs in CI against
  the in-process mock.

Three acceptance criteria below are backed by artifacts: the board
bring-up boot log, the PMU register readback, and the first real fix
uploaded with `201`
([docs/hardware-field-walk.md](docs/hardware-field-walk.md), with its AT
transcript and HTTP exchange in
[docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md)).
The item stays `Next` because three things are still open: the physical
power cuts during flash writes, the `SimModem` defaults (every AT timing
they need is now measured), and the CI `make e2e` run, which waits on V1
(the wire format it must use is now pinned by the V2 vectors, [#16]). Each
criterion notes what landed in [#13] and what remains.

Acceptance criteria:

- **Host half (no hardware needed):** the `host-sim` multi-wake scenario runs
  with its uplink pointed at the `backend/docker-compose.yml` stack, using the
  V2 wire format, from `make e2e` in CI. Every durably queued fix is returned
  by `GET /api/v1/devices/:id/history`.
  - *Landed in [#13]:* `host-sim e2e --backend-url` runs the flow against the
    Compose stack and reconciles every durably queued fix through `GET /history`.
    [#13] reports a local pass: 19 wakes, 16/16 fixes.
  - *Since V4 ([#23]):* CI job `vopr-e2e` runs `host-sim vopr`, a seeded
    multi-wake run of the same stack, against the Compose stack on every PR
    and reconciles every durably queued fix through `GET /history` (green on
    `main` from [#26] through `cf0e034`, and from `0f9bf2d` through
    `5524664`; on `6edd88a` a Docker Hub pull failed before it ran, gap 6).
  - *Open:* running it from `make e2e` in CI (V1). The wire format it must
    use is now pinned by the V2 vectors ([#16]).
- **Board bring-up:** a captured boot log from a physical LILYGO
  T-SIM7080G-S3, committed under `docs/`, shows every on-target self-test
  passing.
  - *Landed in [#13]:* the M3 self-tests are built into the image.
  - *Satisfied:* [docs/hardware-bringup-boot-log.md](docs/hardware-bringup-boot-log.md)
    (2026-12-17, unprovisioned bench build of `ec0a009`). Capture 1 is a
    full boot on USB-C power with no battery: every M1-M6 on-target
    self-test passes (`self-tests: all passed`), and so does the wake-cycle
    dry run. Capture 2 is the tail of the next boot with a Samsung 18650
    connected, reading 3498 mV and charging from USB. The self-tests run on
    the ESP32-S3 but drive `SimModem`, `SimPmu`, and RAM flash, not the
    modem.
- `init_t_sim7080g_s3` runs on the real AXP2101. Register readback matches the
  expected values (TS-pin measurement disabled, DC3 at 3000 mV, BLDO2 at
  3300 mV, BLDO1 on) and DC1 is unchanged.
  - *Landed in [#13]:* the board calls it on the real PMU at every boot.
  - *On hardware since the boot log above:* `AXP2101 detected (chip id 0x4a)`
    and `AXP2101 bring-up: ok`, after which the PMU charged the Samsung 18650
    from USB.
  - *Satisfied:* [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md)
    (2026-12-18, `bench-modem-test`). The eight registers that
    `init_t_sim7080g_s3` configures were read back from the real AXP2101
    before and after a modem session, with identical values both times. TS
    measurement was disabled (`0x30 = 0x01`, `0x50 = 0x10`), DC3 was off at
    3000 mV, BLDO2 off at 3300 mV, BLDO1 on, and DC1 on and never written.
    The readback also caught a wrong assumption: BLDO1 holds 1800 mV
    (`0x96 = 0x0d`), the SIM7080G's 1.8 V level-shifter rail, not the
    3300 mV that `axp2101` (`LdoVoltageMv::LEVEL_SHIFTER`, the readback
    baseline) and `SimPmu` assumed, corrected in the same change. That first
    capture predates the fix, so it shows `baseline FAIL: expected BLDO1 =
    3300 mV`. A re-run of the merged build (`a575dc1`, outdoors, the same
    day) read the same eight values and reported `bring-up baseline PASS (DC1
    never written)` both before and after the modem session.
- `esp-storage` backs `TelemetryQueue` and `ConfigStore` on the real
  `telemetry` and `config` partitions. Queue and config contents survive at
  least 20 physical power cuts made during flash writes, with the same
  pre-state-or-post-state check as `storage/tests/power_loss.rs`.
  - *Landed in [#13]:* the partition lookup and the stores on `esp-storage`
    (`src/flash.rs`).
  - *Open:* the physical power cuts.
- A first real GNSS fix is uploaded over LTE-M or NB-IoT and accepted with
  `201` by a backend instance. The AT transcript and the HTTP exchange are
  committed with credentials redacted.
  - *Landed in [#13]:* the code path, meaning `ModemSession`, the `UART1`,
    PWRKEY, and DTR wiring, provisioning, and the provisioned wake loop.
  - *On hardware:* [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md)
    (2026-12-18, `bench-modem-test`). The real SIM7080G
    (`1951B17SIM7080`) powered on and off gracefully, and a consumer
    Movistar Argentina SIM answered `+CPIN: READY`. The modem registered
    Home on LTE Cat-M1 (`722-07`, band 28, `-51 dBm`) in 36.6 s, and a PDP
    context with `internet.gprs.unifon.com.ar` became active in 369 ms.
    With cellular RF off, BLDO2 and the GNSS engine started (0 satellites
    indoors). The diagnostic does not run `ModemSession`, and at
    the time of these runs it had its own AT loop (it now uses the driver's
    `AtEngine`).
  - *First real GNSS fix:* a second run of the merged build (`a575dc1`),
    outdoors on the same day, registered in 1.73 s, activated the PDP
    context in 442 ms, and saw the first real fix 28.0 s after
    `AT+CGNSPWR=1` (6 satellites in view, HDOP 1.9, HPA 35.8 m, then 22.3 m
    and 15.9 m). The capture showed that the SIM7080G sends the 18-field
    `+CGNSINF` layout (HPA in field 16, no satellites-used field), not the
    21-field one `parse_cgnsinf` read. The parser never saw HPA, scored every
    fix as `HDOP x 5` = 9.5 m, and skipped the satellite gate. Fixed since:
    the field count picks the layout, the satellite gate falls back to
    satellites in view, and host tests replay the captured lines (the
    35.8 m first fix is rejected, the 15.9 m one returned).
  - *On hardware (field walk, 2026-12-21):*
    [docs/hardware-field-walk.md](docs/hardware-field-walk.md). The default
    provisioned image of `b87e796`, untethered on a Samsung 18650,
    took 9 real GNSS fixes over 34.2 min with the production `acquire_fix`
    (HPA 3.5 to 8.3 m) and uploaded every one through `ModemSession` over
    Movistar Argentina LTE Cat-M1 and HTTPS (TLS 1.2, the modem verifying
    the server against the provisioned `ISRG Root X1`). The production
    backend answered `201 Created` to all 9 (no error, no duplicate) and
    stored each 7 to 9 s after it was taken. The collar ran the `config v2`
    (Live, `live_interval_s = 30`) it had adopted over the air, kept it
    across every deep sleep, and recovered on its own after about 20
    minutes indoors. The walk also found three gaps, fixed since on host:
    the warm GNSS timeout (45 s, now 75 s), the
    Live cadence (71 to 86 s instead of 30 s; a Live collar now keeps its
    modem warm between cycles), and `signal_rssi` (`NULL` on every fix; the
    uplink now reads `AT+CSQ` after PDP activation and stamps it on the
    batch).
  - *Satisfied:* by two runs on the same board against the production
    backend. The field walk above
    ([docs/hardware-field-walk.md](docs/hardware-field-walk.md)) had 9 real
    fixes accepted with `201`, without a serial log. The wired capture of
    2026-12-22
    ([docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md),
    `bench-at-trace`) commits the AT transcript and the HTTP exchange of
    one provisioned wake, with the token, the device id and the position
    redacted: a GNSS fix (HPA 24.7 m), registration in 8.0 s, `AT+SHCONN`,
    the 218 B batch, `+SHREQ: "POST",201,657`, and the answer read in two
    `AT+SHREAD` chunks. Its body carries `"signal_rssi":-67`, the first
    signal strength stored from real silicon. The follow-up capture of
    2026-12-23 in the same file has two more `201` uploads, both with
    -69 dBm, read after `AT+SHCONN` because the attach had answered `99,99`.
- AT command timings measured on hardware are compared with the `SimModem`
  defaults, and `SimModem` is updated to match what was observed.
  - *On hardware:* the measured timing table in
    [docs/hardware-modem-diagnostic.md](docs/hardware-modem-diagnostic.md)
    covers boot, SIM, registration, PDP, `AT+CFUN=0`, GNSS power, and
    `AT+CPOWD=1`. Every step stayed well inside the driver's budgets, and
    far slower than `SimModem`'s zero-time defaults. The outdoor re-run
    repeated every command latency within a few milliseconds (`AT+CFUN=0`
    within about 100 ms), but
    registered in 1.73 s instead of 36.6 s, activated PDP in 442 ms (369 ms
    before), and reached a first GNSS fix after 28.0 s, where `SimModem`
    returns a good fix on the first poll. The field walk
    ([docs/hardware-field-walk.md](docs/hardware-field-walk.md)) logged no
    AT timing: it only bounds a whole wake, 71 to 86 s from one fix to the
    next, with each fix stored 7 to 9 s after it was taken.
  - *HTTP/TLS half, on hardware (2026-12-22):*
    [docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md)
    times every AT step of a production wake with an upload. `AT+SHCONN`
    (DNS, TCP, TLS 1.2) took 2.78 s, `AT+SHREQ` 718 ms up to its `201`, and
    the two `AT+SHREAD` chunks (657 B) 77 ms, all inside the driver's
    budgets.
  - *Open:* updating the `SimModem` defaults (a registration time anywhere
    from 1.7 s to 36.6 s, a GNSS fix after several polls, and the HTTP/TLS
    times above). Its `+CGNSINF` reports already have the 18 fields of the
    real modem.

#### M4: Deep sleep, RTC memory, wake sources, measured power. `Planned`

Status: the software half landed in [#18]: one `run_wake_cycle` per boot
followed by deep sleep (since the field walk, a Live collar that got a fix
may chain several cycles in one boot with the modem kept warm, see
[firmware/README.md](firmware/README.md)); `RtcState` and `SleepMeta` in RTC slow memory (80 B,
no `unsafe`), with the clock reconciled against the RTC timer on every wake;
timer, GPIO0, GPIO6, and GPIO3 wake sources with an anti-wake-storm guard;
AXP2101 interrupt enable and clear; a custom panic handler that feeds the
900 s boot-loop breaker; and a 14-boot `host-sim` deep-sleep timeline that
runs in CI. It is verified on the host, by a local Docker Xtensa build, and,
by hand and not in CI, by the `bench-panic-test` and `bench-deep-sleep`
builds on a physical LILYGO T-SIM7080G-S3
([docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)). The item
stays `Planned`, not `Done`, because only the panic-capture criterion below
is satisfied: the 1,000-wake soak, the `GPIO6` and `GPIO3` wakes, and power
profiling have not been done. Each criterion notes what landed in [#18] and
what remains.

Acceptance criteria:

- `run_wake_cycle` runs once per boot, followed by deep sleep for
  `WakeSummary::next_sleep_s`. `RtcState` lives in RTC memory and survives at
  least 1,000 consecutive bench wakes with zero CRC fallbacks.
  - *Landed in [#18]:* the duty cycle in `src/main.rs`; `RtcState` (59 B)
    and `SleepMeta` (18 B) in `.rtc_slow.persistent`, each CRC-checked, with
    a fallback to defaults on a torn image; the `bench-deep-sleep` feature
    for the soak; the 14-boot `host-sim` timeline over simulated RTC memory.
  - *On hardware:* [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)
    (Test 3): seven consecutive `bench-deep-sleep` wakes (`#1` to `#7`), six
    of them from 5 s deep sleeps. `RtcState`'s boot counter and clock
    continued across every deep sleep, so no wake fell back to the default
    state after a CRC failure. The per-wake `RTC state` lines themselves
    were not captured, because the USB-Serial-JTAG port re-enumerates after
    each wake has started.
  - *Open:* the 1,000-wake soak on hardware.
- Wake on timer, button (GPIO0), PMU IRQ (GPIO6), and modem RI (GPIO3) is each
  demonstrated on hardware.
  - *Landed in [#18]:* all four are armed before every sleep, each GPIO only
    if it reads high (the anti-wake-storm guard). The AXP2101 `VBUS_INSERT`,
    `VBUS_REMOVE`, and `PKEY_SHORT` interrupts are enabled and cleared
    through the guarded write path (`axp2101/src/irq.rs`, tested against
    `SimPmu`).
  - *On hardware:* [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)
    (Test 3): timer wakes (`#2` to `#6`, each after a full 5 s sleep), and
    an early wake 2 s into a 5 s sleep after a press of the `GPIO0` button
    (`#6` to `#7`; the clock, reconciled against the RTC timer, went from
    `33 s` to `35 s`). The captured log does not name that wake's source:
    the `woken by:` line was lost to USB re-enumeration, so the attribution
    rests on the button press. All three wake pins were armed before every
    sleep, and no wake came early except `#7`.
  - *Open:* the PMU IRQ (`GPIO6`) and modem RI (`GPIO3`) wakes on hardware.
- Panic-reason capture works: three induced panics within 120 s put the board
  into the 900 s boot-loop sleep, observed on hardware.
  - *Landed in [#18]:* `src/panic.rs` records a location code in RTC memory
    before any output, then resets; the breaker runs before any peripheral
    is touched; `bench-panic-test` panics on a button press; the `host-sim`
    timeline trips the breaker and recovers after the cooldown.
  - *Satisfied:* [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)
    (Test 2, 2026-12-17, `bench-panic-test` build of `ec0a009`). Three
    button-induced panics within 120 s (clock 128 s, 139 s, and 157 s) were
    each recorded in RTC memory as code `0x371b` (`src/panic.rs:101`), and
    the next boot logged `boot loop: 3 panic(s) within 120 s (threshold 3)`
    and entered the timer-only 900 s deep sleep before touching anything
    else. The board was put into download mode before the 900 s ended, so
    the end of that sleep and the recovery after it were not observed on
    hardware; only the `host-sim` timeline covers the recovery.
- Current is measured at the battery terminals with a logging power profiler:
  deep-sleep current, charge per Normal-mode wake (warm fix plus one upload),
  and average current in each of Live, Normal, and Eco. Results are published
  in `docs/BENCHMARKS.md` with the instrument, sample rate, firmware commit, SIM,
  and network.
  - *Open.*
- Battery life for 300, 500, and 1000 mAh cells is computed from the measured
  figures and compared with the estimates in
  [research/hardware-research.md](research/hardware-research.md) (section 4: about
  2-8 mW average and about 1-3 weeks on 500 mAh in Normal mode) and with the
  per-phase model in [research/power-budget.md](research/power-budget.md),
  whose section 7 maps each measurement to the estimate it replaces. The
  difference is reported, not tuned away.
  - *Open:* it needs the measurements above.

#### M5: Normal, Live, and Eco modes, remote config, and provisioning over cellular. `Planned`

Status: the software half landed in [#22]: runtime provisioning (device id,
collar token, backend URL, APN, and CA certificate in the `config`
partition, written from a USB-Serial-JTAG console on the collar or flashed
as an image built by `host-sim provision`, with the build-time variables as
a fallback); a CA certificate sync to the modem only when it changed; and a
config adopted during a wake sizing that wake's sleep. It is verified on the
host and by a local Docker Xtensa build only. The item stays `Planned`
because every criterion below needs a physical board and a cellular
network. Each criterion notes what landed in [#22] and what remains.

Acceptance criteria:

- A `PATCH /api/v1/devices/:id/config` to `live` (endpoint from [#7]) reaches a
  collar over cellular through the upload response and takes effect at the
  next wake. The latency from the `PATCH` to the first Live-cadence fix is
  measured and recorded.
  - *Landed in [#22]:* the wake that adopts a new config sleeps by it
    (battery protection still applies), so Live starts within one old
    interval instead of up to two; `tracker-core/tests/wake_cycle.rs` and
    `host-sim e2e --mock` check it.
  - *On hardware (field walk, 2026-12-21):*
    [docs/hardware-field-walk.md](docs/hardware-field-walk.md). The collar
    ran a Live `config v2` it had adopted over the air before the walk and
    kept it across every deep sleep, but the Live fixes came every 71 to
    86 s outdoors, not every 30 s, because every wake restarted GNSS from
    scratch after `DC3` was cut. Since then a Live collar that got a fix
    keeps its modem warm between cycles within one boot
    (`tracker_core::live_warm_decision`, `ModemSession::park_idle`, the
    board's `run_wake` loop).
  - *On hardware (wired capture, 2026-12-22):*
    [docs/hardware-modem-upload-log.md](docs/hardware-modem-upload-log.md).
    The loop kept the modem powered and began a second cycle 5 s after the
    first, but that cycle did not hot start: `+CGNSXTRA: -2` was still
    there, so `start_gnss` sent `AT+CGNSCOLD` again. The driver now does
    that once per modem power-on.
  - *On hardware (wired capture, 2026-12-23):* the
    [follow-up capture](docs/hardware-modem-upload-log.md#follow-up-capture-2026-12-23-post-atshconn-rssi-and-warm-live-cycles-on-silicon)
    ran that change. The first warm cycle sent no `AT+CGNSCOLD` and had its
    first qualifying fix after 25.4 s (cold starts: 69.0 s and 89.3 s). It
    took 32 s without an upload, so a 30 s cadence was not reached. The
    next cycle took 6 s, but only because the modem repeated the previous
    fix.
  - *Open:* the latency from a `PATCH` over cellular; a Live cadence close
    to `live_interval_s`, and its battery draw, measured on an untethered
    walk with a production build; and a guard in `acquire_fix` against that
    repeated fix.
- Accepted configuration is persisted through `ConfigStore` and survives a
  power cycle. Stale, invalid, or misaddressed updates are rejected on the
  hardware path, checked with the V2 vectors.
  - *Landed:* the board persists an adopted config through `ConfigStore`
    since [#13]. [#22] made that store hold several records, checked by a
    power cut at each of its flash operations.
  - *Open:* the power cycle and the rejections on the hardware path.
- `device_id`, collar token, and CA certificate are provisioned without
  rebuilding the firmware image. The procedure is documented in
  [firmware/README.md](firmware/README.md), and a test that searches the
  captured logs shows the token never appears in them.
  - *Landed in [#22]:* both procedures, in
    [firmware/README.md](firmware/README.md#provisioning). Host tests check
    that no console reply, tool output, error, or `Debug` output contains the
    token (`host-sim`'s `tests/provisioning.rs` also checks every
    16-character window of it).
  - *Open:* provisioning a real collar and searching its captured logs.

#### M6: Watchdog, brownout, dual-slot OTA with rollback, 72 h soak. `Planned`

Status: the software half landed in [#27]: a two-layer hardware watchdog (a
45 s `TIMG0` MWDT fed at every progress boundary, and a 300 s RWDT wake
ceiling that no provisioned wake can feed), armed on every boot and
disabled before deep sleep and before an intentional reset; a portable
dual-slot OTA engine in the ESP-IDF `otadata` format (`storage::ota`), whose
writer checks the image's SHA-256 on the stream and on a full flash
read-back and whose activation rewrites only the inactive `otadata` copy;
a boot gate that confirms a new image only after its self-tests passed,
the PMU came up and the stores mounted, or marks it `Invalid` and resets into the previous one; a streaming HTTPS
`GET` in `sim7080g`; `host-sim` tests of an update end to end and of
watchdog and brown-out resets; a stack high-water monitor; and the
`bench-wdt-test` and `bench-ota-rollback-test` features. Details are in
[firmware/README.md](firmware/README.md#watchdogs-brown-out-and-ota-m6). It
is verified on the host and by a local Docker Xtensa build. On a physical
LILYGO T-SIM7080G-S3, by hand and not in CI, `bench-wdt-test` showed the
phase watchdog resetting a hung chip, bench mode ran 120 s past that
watchdog's 45 s timeout, and bench builds reported stack high-water marks
([docs/hardware-bench-tests.md](docs/hardware-bench-tests.md)). The item
stays `Planned` because no criterion below is fully met on hardware, and
the last one needs a 72 h soak with a real SIM. Four caveats remain open
apart from the hardware:

- The 300 s wake ceiling is shorter than the worst case of one wake's
  timeouts added up (a cold GNSS fix of up to 300 s by downlinked config, a
  180 s LTE attach, 30 s for the PDP context, 60 s for `AT+SHCONN`, and 60 s
  for the HTTP request). A wake that hits several of them is cut by the RWDT
  and counted as a watchdog reset; the soak has to show how often that
  happens before the ceiling is tuned.
- Rolling back an image that hangs or panics before its boot gate is the
  bootloader's job, and needs a bootloader built with
  `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`, which ESP-IDF leaves off by
  default. Whether the bootloader espflash bundles enables it is
  unconfirmed. Without it, the gate still confirms or rejects a new image,
  but an image that hangs or panics before the gate is booted again.
- The backend has no firmware manifest or download endpoint, and the
  protocol cannot deliver the expected SHA-256, so no production wake calls
  `apply_ota_from_modem` yet. It runs only in a self-test (over the
  simulated modem and RAM flash) and in `host-sim`.
- **The rollback semantics changed after M6 landed, and must be revalidated on
  hardware.** The fleet image no longer contains the driver simulators, so
  its boot gate no longer requires the simulated self-tests or the wake-cycle
  dry run: only the pure self-tests, a PMU that takes its configuration, and
  stores that mount. The board feature `self-test` (off by default, on in
  every `bench-*` build) restores the full gate for qualification builds. See
  [what the boot gate proves](firmware/README.md#what-the-boot-gate-proves-and-what-changed).
- Flash encryption stays off: with it on, `flash::locate` refuses `app0`
  and `app1`, and the OTA writer, `otadata`, and the `config` store (which
  holds the collar token) would first need `esp-storage`'s encrypted reads
  and writes.

Each criterion notes what landed and what remains.

Acceptance criteria:

- Watchdogs are enabled. An induced hang resets the board, and `RtcState` and
  the queue survive the reset.
  - *Landed:* since M4 ([#18]), the next boot classifies an MWDT or RWDT
    reset as `ResetCause::Watchdog` and counts an unannounced one as
    `WDT_RESET` in the restored `RtcState`. [#27] arms both watchdogs on
    every boot (`src/watchdog.rs`), feeds the phase watchdog after every
    flash operation, in every modem wait, and per OTA block, and adds
    `bench-wdt-test`, which hangs the firmware after a button release.
    `host-sim`'s `tests/ota.rs` checks that `RtcState`, the queue, and the
    config survive a simulated watchdog reset.
  - *On hardware:* [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md).
    In Test 1, the `bench-wdt-test` hang was reset by the `TIMG0` MWDT
    (`rst:0x7 (TG0WDT_SYS_RST)`, classified `CoreMwdt0`), and the next boot
    restored `RtcState` and counted the unannounced reset as `0x0002`
    (`WDT_RESET`). In Test 2, bench mode ran 120 s past the 45 s timeout
    without a reset, so the phase watchdog was fed.
  - *Open:* the queue's survival across a watchdog reset on hardware (the
    queue and the config were both empty in that run), the time from the
    hang to the reset (not measured), and the 300 s RWDT ceiling firing on
    hardware.
- A bench supply sag causes a brownout reset with no queue or config
  corruption.
  - *Landed:* since M4 ([#18]), `SysBrownOut` maps to
    `ResetCause::Brownout`, counted as `BROWNOUT_RESET`. [#27] adds a
    simulated brown-out to `host-sim` (`SimChip::brownout`): `RtcState`,
    the queue, and the config survive it, and a brown-out torn into a queue
    write keeps the queued fixes in every tear mode. Every flash structure
    (the queue, the `config` records, and `otadata`) now has a power-cut
    replay test.
  - *Open:* the bench supply sweep under modem load, which shows which reset
    reason a real sag produces and whether RTC memory survives it. esp-hal
    1.2.3 has no brown-out API, so the detector keeps its default threshold.
- OTA writes the inactive slot (`app0` or `app1` in
  [partitions.csv](firmware/boards/lilygo-t-sim7080g-s3/partitions.csv)),
  verifies the image, and rolls back automatically if the new image fails its
  self-test before it is marked valid. Both a successful update and a forced
  rollback are demonstrated on hardware.
  - *Landed in [#27]:* `OtaWriter` refuses the running slot, checks the
    `0xE9` image magic, and verifies the SHA-256 on the stream and on a full
    read-back; `OtaDataStore` refuses an update while the running image is
    unconfirmed and activates a slot by rewriting only the inactive
    `otadata` copy. On the board, `OtaBootGate` forces a full boot for an
    image awaiting verification and marks it `Valid` only if every
    self-test in the build passed, or `Invalid` before a reset into the previous slot,
    and `apply_ota_from_modem` downloads through
    `ModemSession::http_get_stream`. `bench-ota-rollback-test` forces the
    rollback. `storage/tests/ota_power_loss.rs` cuts power at every
    `otadata` write and erase (84 replays), and `host-sim`'s `tests/ota.rs`
    runs an update end to end over `SimModem`, a failed boot gate, a hang
    before the gate, and bad downloads.
  - *Open:* both demonstrations on hardware, with the default image, whose
    gate is lighter than the one M6 landed (see the gaps above); the
    bootloader's rollback support confirmed on the bench; and a backend endpoint that serves the
    image and its SHA-256.
- A 72 h soak on at least one board with a real SIM ends with zero lost fixes
  (flash queue reconciled against backend rows) and zero unexplained resets.
  Stack high-water marks are reported.
  - *Landed in [#27]:* `StackMonitor` (`src/stack.rs`) samples the stack
    depth at every phase-watchdog feed and logs the deepest sample before
    every sleep, as `stack high-water observed: N B`. It is a lower bound:
    an interrupt handler, or a frame between two samples, can go deeper.
  - *On hardware, bench paths only:*
    [docs/hardware-bench-tests.md](docs/hardware-bench-tests.md) reports
    `192 B` on the boot-loop breaker path and `42,192 B` on a full
    `bench-deep-sleep` wake that runs every M1-M6 self-test (about 16.4% of
    the 257,968 B `.stack`), with the radio off.
  - *Open:* the soak itself, and with it the real stack headroom and how
    often the 300 s wake ceiling cuts a wake in real coverage.

#### M7: Board crate on the esp-hal 1.3+ / esp-rtos 0.5 release train. `Planned` (blocked on an `idf-rust` image with Rust 1.100)

Scope: move `firmware/boards/lilygo-t-sim7080g-s3` from the esp-hal 1.2
release train (`esp-hal` 1.2.3, `esp-rtos` 0.4.0, and the matching
`esp-bootloader-esp-idf`, `esp-storage`, `esp-println`, and `esp-backtrace`)
to the esp-hal 1.3+ / esp-rtos 0.5 train. This is a dependency upgrade, not a
feature milestone, so the roadmap table in
[firmware/README.md](firmware/README.md) does not list it. No other item in
this file blocks it.

Blocker: `esp-hal` 1.3.0 and `esp-rtos` 0.5.0 (released 2026-12-08), and
the `esp-sync` 0.4.0 they depend on, declare `rust-version = "1.100"`. The
board builds only with the toolchain in
[firmware/Dockerfile](firmware/Dockerfile),
`espressif/idf-rust:esp32s3_1.95.0.0` pinned by digest, and declares
`rust-version = "1.95"`. No official `idf-rust` image ships Rust 1.100 yet.
The header of the board's
[Cargo.toml](firmware/boards/lilygo-t-sim7080g-s3/Cargo.toml) records the
same reason for staying on 1.2.

Why:

- Newer `esp-hal` and `esp-rtos` features and fixes. Nobody has assessed yet
  which of them this board needs.
- `cargo audit` finds no vulnerability in the board's
  [Cargo.lock](firmware/boards/lilygo-t-sim7080g-s3/Cargo.lock), but it
  reports 11 warnings. Nine are `unsound` advisories against `heapless` 0.8.0
  (RUSTSEC-2026-0574 through RUSTSEC-2026-0582), which `esp-sync` 0.3.0 pulls
  in through `embassy-sync` 0.6.2 and 0.7.2. `esp-sync` 0.4.0 no longer
  depends on `embassy-sync` 0.6 or 0.7, so this migration removes them. The
  other two are `unmaintained`: `paste` 1.0.15 (RUSTSEC-2024-0436) and
  `unsafe-libyaml` 0.2.11 (RUSTSEC-2024-0449). The migration does not remove
  those: `esp-hal` 1.3.0 still depends on `paste`, and `esp-config` 0.9.0 on
  `serde_yaml` 0.9 and, through it, `unsafe-libyaml`.

Until this lands, CI `firmware-host` audits the board lockfile without
`--deny warnings`, so it fails only on vulnerabilities. It audits the host
workspace's lockfile with `--deny warnings`
([.github/workflows/ci.yml](.github/workflows/ci.yml)).

Every bench capture in `docs/` was made on `esp-hal` 1.2.3 and `esp-rtos`
0.4.0. The criteria below do not re-run any of them, so the migrated image
stays unverified on silicon until a new capture covers it.

Acceptance criteria:

- Once Espressif ships an ESP32-S3 `idf-rust` image with Rust 1.100 or newer,
  [firmware/Dockerfile](firmware/Dockerfile) pins it by tag and digest. The
  board's `rust-version` is raised to match. The portable crates'
  `rust-version = "1.95"` can stay, because it is a minimum.
- The board's [Cargo.toml](firmware/boards/lilygo-t-sim7080g-s3/Cargo.toml)
  requires `esp-hal` 1.3+ and `esp-rtos` 0.5+, with the companion crates on
  the matching versions. Its
  [Cargo.lock](firmware/boards/lilygo-t-sim7080g-s3/Cargo.lock) is
  re-resolved with the new toolchain
  (`firmware/scripts/build-esp32s3.sh --update-lockfile`). The version table
  in [firmware/README.md](firmware/README.md#toolchain-and-dependency-versions)
  says the same.
- [build-esp32s3.sh](firmware/scripts/build-esp32s3.sh) passes:
  `clippy -D warnings`, a warning-free Xtensa release build, and the
  `espflash save-image` fit check for `app0`. This runs in local Docker only
  until V1 adds `firmware-xtensa` to CI (gap 3).
- `cargo audit --file firmware/boards/lilygo-t-sim7080g-s3/Cargo.lock --deny unsound`
  passes (today it fails on the nine `heapless` advisories). The board
  audit step in CI `firmware-host` gains `--deny unsound`, so an
  unsound dependency fails CI. `--deny warnings` stays off for as long as
  the release train depends on the unmaintained `paste` and
  `unsafe-libyaml`.

### Track 2: Backend (`backend/`, Elixir and Phoenix on the BEAM + TimescaleDB + PostGIS)

The backend is an Elixir project (Phoenix + Bandit + Ecto/Postgrex,
Erlang/OTP 28) under `backend/lib/` and `backend/test/`. Its current code
base dates from [#47] (foundation and telemetry ingestion), [#49] (owner
auth, dashboard API, community map, WebSockets), [#51] (Web Push, webhooks,
delivery worker), and the cutover that moved it into `backend/`. The
milestones below with lower PR numbers landed before it and were carried
over.

#### B0: Telemetry prototype, live updates, versioned migrations. `Done (#2, #5)`

#### B1: Collar protocol: batch upload, remote config, collar auth, battery alerts. `Done (#7)`

Collar tokens cover the two telemetry endpoints only. [#7] left the dashboard
routes unauthenticated; owner sessions came with [#20] (B2, gap 8). The PR
calls this work "Milestone 1" and its web half "Milestone 2"; this file calls
them B1 and F1. See [CHANGELOG.md](CHANGELOG.md).

#### B2: Owner authentication, tenant isolation, rate limiting, CORS. `Done (#20, #21, #25, #55, and the B2 hardening follow-up)`

Status: owner authentication, tenant isolation, the production startup
guard, and the community pet map API (`GET /api/v1/community/pets`,
`PATCH /api/v1/devices/:id/sharing`, which no criterion below asked for)
landed in [#20]. [#21] added `GET /api/v1/auth/demo-accounts`, which returns
`404` unless `DEMO_MODE=true`, and [#25] made the production guard also
refuse `DEMO_MODE=true`. [#55] and its follow-ups replaced passwords with
Sign in with Google and Apple, so the credential-storage criterion no longer
applies. The hardening follow-up added the rate limits, the CORS allowlist,
the cutoff for token-less legacy collars, and the auth test that reads the
route table. Each criterion notes where it landed.

Acceptance criteria:

- Every non-collar REST route and both WebSocket routes require an owner
  credential; without one they return `401`. A test enumerates the router's
  route table and checks each route's auth requirement, so a new route added
  without auth fails CI.
  - *Landed in [#20]:* the `401` on every dashboard REST route and both
    WebSocket routes. `router_test` (CI `backend-unit`) checks it for a
    hand-written list of owner routes, and CI `backend-e2e` checks it for
    `/api/v1/devices`, `/api/v1/community/pets`, `/api/v1/auth/me`, and the
    `/api/v1/ws` handshake. [#32] added its 10 owner routes (push
    subscriptions, webhooks, deliveries) to that list by hand.
  - *Landed in the hardening follow-up:* `router_test` derives the routes from
    the router's table. Every route is public, a collar upload, or an owner
    route (`test/support/route_table.ex`); anything not listed as one of the
    first two must answer `401` without a session.
- Tenant isolation is tested per resource: owner A cannot read or change owner
  B's devices, safe zones, alerts, history, or config, and `/api/v1/ws` only
  delivers events for the caller's devices.
  - *Landed in [#20]:* `simulate_collar.py --verify-ws` (CI `backend-e2e`)
    has a second owner try 14 REST calls and the device WebSocket against the
    first owner's device (device, config, sharing, token rotation, safe
    zones, latest position, history, alerts, and alert `ack`). Every one gets
    `404`, and nothing changes. `events_test` checks the per-owner WebSocket
    filters, and the simulator checks that the second owner's `/api/v1/ws`
    receives the first owner's community map events and none of its private
    events. [#21]'s
    `simulate_community.py --verify` repeats the isolation check as each of
    5 owners.
- Token-less legacy devices from [#7] have a documented cutoff. After it,
  ingestion without a token returns `401`, and a test covers this.
  - *Landed in the hardening follow-up:* the cutoff is the version that
    contains it, with no grace period. A device without a stored token gets
    `401` on both upload routes, whatever the request carries, until its token
    is rotated ([backend/README.md](backend/README.md#token-less-legacy-collars)
    has the query that lists such devices and how to recover them).
    `device_token_test` and `telemetry_controller_test` cover it, and CI
    `backend-e2e` checks it against PostgreSQL. Devices created before `004`
    also have no owner, so an operator has to assign one in SQL first.
- Ingestion and auth endpoints are rate-limited per collar token and per owner,
  returning `429` with `Retry-After`. Tests check the limits. (The firmware
  already treats `429` as a transient failure and backs off.)
  - *Landed in the hardening follow-up:* `TELEMETRY_UPLOADS_PER_MINUTE` (1200)
    per collar token, or per named device without one, and
    `AUTH_REQUESTS_PER_MINUTE` (300) per client address on the sign-in routes
    and per owner on `/api/v1/auth/me`
    ([backend/README.md](backend/README.md#rate-limits)).
    `telemetry_controller_test` and `auth_rate_limit_test` check them.
- CORS uses an explicit allowlist and denies by default; covered by tests.
  - *Landed in the hardening follow-up:* `CORS_ALLOWED_ORIGINS`, empty by
    default and without wildcards; `cors_test` covers it
    ([backend/README.md](backend/README.md#cross-origin-requests-cors)).
- The credential storage scheme (for example argon2id) is recorded in a
  decision record. Startup fails in production mode if `SECRET_KEY_BASE` still
  has its insecure development default.
  - *Landed in [#20] and [#25]:* the startup guard. With
    `APP_ENV=production`, `config.check_production` refuses to start the API
    if `SECRET_KEY_BASE` is unset, shorter than 32 characters, or the
    development value ([#20]), or if `DEMO_MODE=true` ([#25]); `config_test`
    covers both refusals.
  - *Superseded by [#55] and its follow-ups:* there are no passwords to
    store. Owners sign in only with Google or Apple, the PBKDF2 password
    sign-in of [#20] is removed, and with `APP_ENV=production` the API also
    refuses to start without a provider, without an `https://`
    `PUBLIC_BASE_URL`, or with `DEV_AUTH_ENABLED=true`
    ([docs/oauth-setup.md](docs/oauth-setup.md)).

#### B3: Polygon safe zones and external alert delivery. `Done (#29, #32)`

Delivered in two PRs, each green in CI on its merge commit (`345ec91`,
`b9a42f6`). [#29] meets the first two criteria. Migration
[005_polygon_safe_zones.sql](backend/priv/migrations/005_polygon_safe_zones.sql)
adds `boundary GEOGRAPHY(POLYGON, 4326)` next to the circle columns, and
`safe_zones_shape_fields_check` keeps each row one shape or the other. A
ring is refused with `400` by `domain/polygon.ex` (unclosed, fewer than 4
entries, self-intersecting, zero area, 180 degrees of longitude or wider)
and then by PostGIS (`ST_IsValid`, smaller than half the Earth); `polygon_test`
holds concave and antimeridian fixtures in both orientations. Polygons go
through the same `safe_zone_states` and `geofence.decide` state machine as
circles, with `ST_Covers` and `ST_Distance` on the geography, and
`geofence_test` checks 240 seeded random point sequences over concave and
antimeridian rings against a reference model. CI `backend-e2e` checks the
`005` schema and runs `simulate_collar.py`'s polygon steps against live
PostGIS. [#32] meets the third. Migration
[006_alert_deliveries_push_and_webhooks.sql](backend/priv/migrations/006_alert_deliveries_push_and_webhooks.sql)
adds `push_subscriptions`, `webhooks`, and the `alert_deliveries` outbox,
filled in the transaction that stores the alert. A supervised worker sends
every alert through Web Push (RFC 8292 VAPID ES256 and RFC 8291
`aes128gcm`, in pure OTP `crypto`) and through webhooks signed with
HMAC-SHA256, at least once, with the alert id as the idempotency key
(`X-Internet-Of-Dogs-Delivery-Id`, `X-PetTracker-Delivery-Id` before the
rename; the webhook `Idempotency-Key`; and the Web Push `Topic`),
exponential backoff that honors `Retry-After` up to 5 minutes, a
`dead_letter` state after `DELIVERY_MAX_ATTEMPTS` or a permanent `4xx`,
and a push subscription deleted on `404` or `410`. A fake receiver
processes each alert id exactly once across retries both in ExUnit
(`backend/test/support/fake_receiver.ex`; CI `backend-unit`) and in
[`verify_deliveries.py`](backend/scripts/verify_deliveries.py) (CI
`backend-e2e`). Test counts are in [CHANGELOG.md](CHANGELOG.md). Two
criteria are met with a caveat, and one gap is outside them:

- "A property test ... checks that the emitted alerts equal the
  transitions of a reference model": it runs over the pure Elixir
  `Polygon.contains?/3` (straight edges in longitude and latitude) and
  `geofence.decide`, applied the way ingestion applies them. Ingestion
  itself decides containment in PostGIS, on great-circle edges, and
  PostGIS is checked only on the fixed shapes of `simulate_collar.py` (a
  concave L and a ring across the antimeridian, each in both
  orientations).
- "A fake receiver in tests sees each alert id handled exactly once": the
  fake receivers deduplicate by alert id, as a real receiver must; the
  sender only delivers at least once, and `delivery_test` shows that a
  lost response makes it send the same alert id again. Web Push is tested
  only against those receivers, over `http://` in CI (allowed outside
  `APP_ENV=production`), never against a real push service.
- Outside the criteria: delivery URLs are checked for scheme, host,
  credentials, and fragment, and redirects are never followed, but private,
  loopback, and link-local addresses are not refused, so an owner can aim
  a webhook or push endpoint at the server's own network (server-side
  request forgery). This should be closed before any public deployment.

Acceptance criteria:

- A migration adds `GEOGRAPHY(POLYGON, 4326)` zones alongside circles. Invalid
  polygons (`ST_IsValid` false, unclosed, self-intersecting) are rejected, with
  test fixtures for concave shapes and shapes near the antimeridian.
- Polygons keep the same out-of-order-safe state machine as circles. A property
  test generates random point sequences and checks that the emitted alerts
  equal the transitions of a reference model.
- Each alert is delivered through Web Push (VAPID) and through webhooks signed
  with HMAC-SHA256, at least once, using the alert id as the idempotency key,
  with retry backoff and a dead-letter state. A fake receiver in tests sees
  each alert id handled exactly once across retries.

#### B4: Retention, observability, production TLS deployment, load benchmarks. `Planned`

Acceptance criteria:

- A migration adds TimescaleDB compression and retention policies on
  `telemetry`. CI `backend-e2e` checks that they exist via
  `timescaledb_information.jobs`.
- A Prometheus-format metrics endpoint exposes ingestion rate, request latency
  histograms, DB pool usage, WebSocket subscriber count, and alert delivery
  failures. E2E scrapes it.
- The production deployment is documented in `docs/` (TLS termination,
  secrets, backups). A restore drill is run once and its result recorded.
- A checked-in load script produces results in `docs/BENCHMARKS.md`: sustained
  ingestion rate with p50 and p99 latency for a stated number of simulated
  collars on stated hardware, plus a 24 h soak with zero errors and flat memory.
  It is re-run before each release, and the results are compared with the
  previous run.

#### B5: Community map location privacy (P0 to P2). `Planned` (P0 done in #34; P1 and P2 paused)

The design, threat model, and test matrix are in
[research/location-privacy.md](research/location-privacy.md) ([#31]), which
splits the work into three PRs. Status: P0 landed in [#34]. Migration
[007_community_privacy_hardening.sql](backend/priv/migrations/007_community_privacy_hardening.sql)
materializes the public projection in `devices.community_*`, and the
community read path selects and filters only those columns, which closes
the SQL `LIMIT` oracle (V1 in the research document) by construction. Lost
is explicit (`POST` and `DELETE /api/v1/devices/:id/lost`, 24 h by default)
and no longer tied to `tracking_mode`. Sharing is opt-in: `map_visibility`
defaults to `lost_only`, and `007` downgraded existing `community` devices.
Approximate positions are static owner-keyed anchors within 150 m of the
fix, with no 15-minute re-jitter; a fix that leaves the published state
unchanged sends no WebSocket frame; and an optional
`owners.community_handle` replaces the owner's account name on the map.
[`privacy_probe.py`](backend/scripts/privacy_probe.py) `--verify` runs in CI
`backend-e2e` with a victim, a Sybil, and an attacker account. The item
stays `Planned` because P1 and P2, which protect the home itself, are not
built; both are paused while work focuses on the physical device. Their
product decisions are confirmed in the research document's
[§7](research/location-privacy.md#7-open-product-and-engineering-decisions).

P1, core home protection (migration `009` or later), the next phase:

- An owner-scoped asymmetric Home Privacy Zone (`owner_privacy_zones`). Its
  centre is offset from the home by a secret vector drawn uniformly over the
  disc `d in [0, 0.55 R]`; presets are 400 m urban, 700 m suburban, and
  1,500 m rural; hysteresis uses `R_out = R_in + 100 m`, a 2-fix exit
  streak, and a `privacy_zone_updated_at` guard against stale fixes. The
  home point the owner enters is discarded once the offset is drawn.
- A Lost mode Home Guard: exact broadcast is held while the pet is inside
  the zone, unless the owner overrides it for that incident after a
  warning, and is paused automatically when a lost pet re-enters `R_in`.
- Outside the zone, a pure-Elixir owner-keyed secret-origin hexagonal grid
  (`R_hex = 300 m`, one static anchor drawn uniformly in each hexagon, and a
  600 m circle as the advertised halo), timestamps floored to 15 minutes
  (`date_bin`), and a 15-minute publication delay through a
  `community_pending_updates` queue and a supervised `community_ticker` OTP
  actor, which also expires overdue lost reports.
- Adversarial tests T2 (hexagon averaging), T3 (hysteresis, with
  out-of-order batches), T4 (one zone and grid per household), T5 (Home
  Guard hold, override, and auto-pause), and T7 (a delay queue that a
  continuous walk cannot starve, and the `date_bin` constraint).

P2, community belonging and anti-scraping (migration `010` or later), after
P1:

- A static Neighborhood Roster (`GET /api/v1/community/roster`) for pets
  hidden at home: membership only, with no live occupancy, coordinates, or
  wake timestamps, and a cell with fewer than 5 distinct owners merged into
  its parent (`k >= 5`).
- An automatic nighttime home-cluster prompt (a rolling 7 nights, 00:00 to
  05:00 local solar time).
- Viewport-scoped WebSockets (an inbound `community_viewport` frame, at most
  25 km x 25 km, one re-subscription per 10 s), bounded REST area queries,
  a 7-day freshness cutoff, and per-owner and per-IP rate limits (`429` with
  `Retry-After`, with B2's limiter).
- Adversarial tests T8 (viewport scoping and rate limits), a roster
  k-anonymity test, and the T9 fail-closed privacy mutants `m1` to `m8`,
  added to V3's mutant list.

#### B6: Platform admin portal: operator console and audited support API. `In review (#53)`

Operators need to see the whole fleet and handle common support cases
without database access, while the owner routes and the community map keep
every privacy guarantee above.

Acceptance criteria:

- Admin is a role on the owner account that no request can grant itself:
  `ADMIN_EMAILS` promotes accounts at registration and at startup, only an
  admin promotes another one, nothing demotes automatically, and the last
  admin cannot be demoted, even by two admins demoting each other at once.
- A read API under `/api/v1/admin/*` (overview, owners, devices with an
  operational status, deliveries, audit log) with search, filters, and
  paging. Every route is admin only (`401`, `403`, cross-origin writes
  refused) and `cache-control: no-store`, no response carries a secret, and
  admins get no extra visibility on the owner routes.
- Audited support actions (change a role, revoke an owner's sessions, clear
  a lost report with the owner's own rules and live updates, retry a dead
  letter), each writing its `admin_audit_logs` entry in the same
  transaction; actions that change nothing leave no entry.
- A browser console at `/admin` with the live map's Content Security
  Policy, no HTML string sinks, and every action behind a confirmation.
- CI `backend-e2e` checks all of the above end to end, including the
  startup promotion.

Status: [#53] (open, CI green at its head `b45bad3`) adds migration
[008_admin_roles_and_audit.sql](backend/priv/migrations/008_admin_roles_and_audit.sql),
the `ADMIN_EMAILS` bootstrap, the 11 `/api/v1/admin/*` routes, the audit
log, and [`verify_admin.py`](backend/scripts/verify_admin.py) and the
startup promotion check in CI `backend-e2e`. A follow-up stacked on it adds
the `/admin` console (`admin.html`, `admin.css`, `admin.js`,
`admin-api.js`), the live map's **Admin** link,
`simulate_community.py --with-admin`, and `GET /admin` checks in
`router_test` and `verify_admin.py` (see
[docs/live-demo.md](docs/live-demo.md#showing-the-platform-admin-console-admin)).
Neither is on `main`. Known gaps once they land: admin sessions are
ordinary 7-day owner sessions, with no re-authentication or second factor
for support actions; reads are not audited, so an admin can look at any
pet's exact position without leaving a trace; the audit log has no
retention policy; the admin routes have no rate limit; and the console's
browser behaviour is checked only by a local headless-browser run, not in
CI.

### Track 3: Web app and companion client (`backend/priv/static/`, then PWA or mobile)

#### F0: Live OpenStreetMap map served by the backend. `Done (#2)`

#### F1: Interactive OpenStreetMap PWA. `Done (#7)`

Its 82 headless Chromium checks ran locally and are **not in CI** ([#7] does
not change [ci.yml](.github/workflows/ci.yml)); F2 moves them into CI, a
step that is paused for later. See
[CHANGELOG.md](CHANGELOG.md).

#### F2: Owner login, polygon zones, service worker and Web Push, multi-pet view. `Planned` (B2 and B3 are done)

Status: two PRs have landed parts of it. [#21] landed the parts that needed
only B2's owner authentication: sign-in, registration, and logout, with a
return to the sign-in screen on any `401`; the zero-`innerHTML` CI check; a
read-only community pet map layer; per-pet sharing controls in the
inspector; and, with `DEMO_MODE=true`, a demo user switcher. [#29] landed
polygon zones in the UI: interactive drawing in the safe-zone editor
(vertices placed by click, dragged, inserted at midpoints, and removed;
undo, clear, and close), client-side validation in `polygon.js` with B3's
ring rules, and `L.polygon` rendering on the map; [#29] reports 14 headless
browser checks of it, run locally. B3's delivery half ([#32]) already sends Web
Push to any registered subscription, but the page never registers one.

The rest of F2 is **paused for later**, by decision, and listed here so it
is not dropped:

1. **Offline service worker.** `/sw.js` precaches the app shell
   (`index.html`, the styles, the JavaScript modules, and the manifest),
   never caches `/api/*` responses, and serves an offline fallback when
   the network is down.
2. **Browser Web Push.** A subscription UI that fetches
   `GET /api/v1/push/vapid-public-key`, calls `PushManager.subscribe`, and
   registers the result with `POST /api/v1/push/subscriptions` (and
   unsubscribes); a notification for an alert that arrives with the tab
   closed, tested end to end against a test push endpoint; optionally, UI
   to manage [#32]'s webhooks, which today only the REST API reaches.
3. **Headless browser suite in CI.** A `browser-e2e` job (for example
   Python with Playwright) covering F1's checks, login, logout, and session
   expiry with two owners, the multi-pet view, polygon drawing with browser
   and server validation, the offline service worker, and Web Push with the
   tab closed.

The item stays `Planned` until those three land.
Each criterion notes what landed in [#21] and [#29] and what remains.

Acceptance criteria:

- The headless browser suite (F1's checks plus the new ones) runs in CI on
  every PR. The zero-`innerHTML` rule becomes a CI check (a lint or grep over
  `priv/static/`) instead of a convention.
  - *Landed in [#21]:* the zero-`innerHTML` check. CI `backend-unit` greps
    `backend/priv/static/` for `innerHTML`, `outerHTML`, and
    `insertAdjacentHTML` and fails on any match.
  - *Open (paused for later):* the browser suite in CI (item 3 above).
    [#7]'s 82 checks, [#21]'s 22 assertions, and [#29]'s 14 checks ran
    locally only.
- Login, logout, and session expiry are covered by browser tests with two
  owners, and the UI never shows the other owner's devices.
  - *Landed in [#21]:* the sign-in, register, and logout UI (`auth.js`;
    the password forms were later replaced by **Continue with Google** and
    **Continue with Apple**, after [#55]). Any
    `401` returns the page to the sign-in screen, and signing out or
    switching demo user closes the WebSocket and clears every device, zone,
    alert, and community pet before the next owner's data loads. On the API
    side, two-owner isolation is tested in CI (B2).
  - *Open (paused for later):* the browser tests with two owners, including
    session expiry (item 3 above).
- Polygons drawn in the UI are accepted by B3 validation. Invalid shapes are
  rejected both in the browser and by the server, with tests for both.
  - *Landed in [#29]:* drawing in the safe-zone editor (`zone-editor.js`),
    the browser check in `polygon.js`, which refuses an invalid ring before
    it is sent, and B3's server validation, whose tests run in CI
    (`polygon_test` and `safe_zone_test` in `backend-unit`, 13 invalid rings
    in `simulate_collar.py` in `backend-e2e`). [#29] reports 31 fixtures run
    against `polygon.js` and 14 headless browser checks (Brave over CDP: a
    self-intersecting bowtie refused in the browser, a concave L drawn and
    saved, inside and outside updates, the shape locked while editing,
    WebSocket sync, and no JavaScript, console, or CSP errors), all run
    locally; neither the fixtures nor the browser script is checked in.
    `polygon.js` repeats the server's rules by hand, so the two can drift.
  - *Open:* the browser-side tests in CI, part of the paused browser suite
    (item 3 above).
- The service worker loads the app shell offline. A Web Push notification for
  an alert arrives with the tab closed, tested end to end against a test push
  endpoint.
  - *Landed on the backend in [#32]:* Web Push sending (VAPID and RFC 8291),
    `GET /api/v1/push/vapid-public-key`, and the subscription routes, tested
    against a fake push endpoint in CI `backend-e2e`. Nothing in the page
    uses them.
  - *Open (paused for later):* the service worker and the browser
    subscription, and the end-to-end test with the tab closed (items 1 and 2
    above).
- The multi-pet view shows every device of the owner, each with its own status
  and the last-fix age.
  - *In the UI since F1 ([#7]):* a card per device with its status badge and
    the time of its last fix. Since [#20] the list holds only the caller's
    devices, and since [#21] each card also shows a `Private` or `Lost only`
    chip.
  - *Open (paused for later):* a browser test in CI that checks it (item 3
    above).

#### F3: Decide on a dedicated frontend or native mobile app. `Done`

Decision: build a native iOS and Android companion app in `/mobile` using **React Native** (TypeScript), keeping the existing web app (`backend/priv/static/`) as the desktop/browser client. Native mobile push delivery (APNs/FCM via the Expo Push API, migration `010_mobile_push_tokens.sql`) landed on the backend in [#61].

#### F4: React Native iOS and Android companion app (`/mobile`). `Planned`

Detailed architecture, backend integration notes, and milestones (M0–M5) live in [docs/mobile-app-plan.md](docs/mobile-app-plan.md).

Summary of milestones and acceptance criteria:

- **M0 (Scaffold & Contracts):** React Native TypeScript project in `/mobile` (`ios/` + `android/`), typed `/api/v1` client using `Authorization: Bearer pts_...`, and passing unit tests + simulator/emulator boot against `/health`.
- **M1 (Auth & Live Updates):** Mobile OAuth handoff (Google/Apple + Demo/Dev sign-in), Keychain/Keystore session persistence, and `/api/v1/ws` live updates with `AppState` reconnection.
- **M2 (Live Map & History):** `react-native-maps` pet markers, `ECO`/`LIVE` mode toggle, collar management, and history route playback.
- **M3 (Safe Zones & Alerts):** Interactive circular safe-zone editor (polygon creation hidden, matching [#57]; existing polygons rendered read-only) and alerts inbox with `ack`.
- **M4 (Community, Lost Mode & Native Push):** Bounding-box community map, `Report Lost` / `Mark as Found`, Android `geofence_alerts` / `battery_alerts` channels, `/api/v1/push/mobile-tokens` registration, and notification deep linking.
- **M5 (Offline, E2E & Release):** Offline state handling, Maestro E2E suite, and iOS/Android store readiness.

### Track 4: Hardware, bench measurements, field validation (`research/`, `docs/`, `hardware/`)

#### H0: GNSS power research, hardware research, commercial comparison. `Done (#1, #3, #10, #17)`

[research/hardware-research.md](research/hardware-research.md) and
[research/COMPARISONS.md](research/COMPARISONS.md), moved under `research/` by
[#11], which also added
[research/backend-and-database.md](research/backend-and-database.md).
[research/power-budget.md](research/power-budget.md) ([#17]) adds a
first-order energy model of the wake cycle, battery sizing, the peak-current
and brownout budget, and a monthly cellular data estimate; its section 7 maps
each estimate to the M4 or H1 measurement that replaces it. See
[CHANGELOG.md](CHANGELOG.md).

[research/hybrid-positioning.md](research/hybrid-positioning.md) ([#80])
extends this baseline beyond a sky-facing GNSS patch with a four-layer
cascade: BLE proximity, then a passive Wi-Fi BSSID scan, then
orientation-tolerant GNSS, then cellular positioning (LBS). It is a proposal,
except that uploads now carry the serving cell and its neighbors, which the
backend stores privately: the firmware does not use the ESP32-S3 radio, and the
backend calls no geolocation service. Its three bench experiments are listed
under H1.

#### H1: Dev-kit bench validation. `Next` (gated on hardware in hand; runs alongside M3)

Acceptance criteria:

- A LILYGO T-SIM7080G-S3 with a real IoT SIM in the target region: LTE-M and
  NB-IoT attach success rate, time to attach, RSRP/RSRQ, and the roaming
  partner, over a stated number of attempts at a stated set of locations.
  Published in `docs/BENCHMARKS.md`.
- The SIM7080G has no LTE Cat-1 bis mode, so the Cat-1 bis comparison uses a
  second kit from section 6 of
  [research/hardware-research.md](research/hardware-research.md), measured with the
  same protocol. The LTE-M/NB-IoT versus Cat-1 bis choice is then recorded as a
  decision record based on those numbers.
- PSM current is measured at the battery input. TTFF distributions (median and
  p90, at least 30 fixes per condition) are reported for cold, warm, and
  A-GNSS-assisted starts, under open sky, in an urban canyon, and indoors near
  a window.
- Every measurement row records firmware commit, instrument, sample rate,
  SIM/operator, location class, and date. Attach time, TTFF, PSM current, and
  bytes per upload replace the matching estimates through the bridge table in
  [research/power-budget.md](research/power-budget.md) (section 7).

Next bench experiments on the dev kit, with no new PCB. Procedures and
decision rules are fixed in
[research/hybrid-positioning.md](research/hybrid-positioning.md#7-next-experiments-no-new-pcb)
(section 7). Results go to [docs/BENCHMARKS.md](docs/BENCHMARKS.md) with the row
metadata above, and never include real BSSIDs, SSIDs, cell ids, TACs, or
coordinates. B runs first (largest modeled saving), A can run alongside it, and
C has a first pilot but waits for the helical and flex antennas to be bought.

- **Experiment A (`AT+CENG=1,1`):** measure serving-cell and neighbor-cell
  reporting on Movistar Argentina's LTE Cat-M1 network at 5 or more sites, and
  test whether HERE Network Positioning and Unwired Labs resolve those cells,
  with the serving cell alone and with neighbors. A first indoor read
  (2026-12-23) settled the answer's format and showed the serving cell only.
  An indoor `bench-ceng-survey` run (2026-12-28) answered 30 of 30 reads, with
  a median and maximum of 2 neighbors, but none in the first 10 s: production's
  single read right after attach is too early to see them. An untethered
  battery walk the same day, with the opt-in `ceng-neighbor-wait` feature (not
  on `main` yet; polls for up to 30 s, until 2 neighbors), stored 60 fixes in
  62.7 min over 1.54 km, each paired with a cell observation, with a median
  accuracy of 11.6 m and the battery going from 99% to 94%. At least 1 neighbor
  was seen on 43 of 60 wakes (71.7%) and at least 2 on 10 (16.7%), against 5 of
  5 wakes with at least 2 on USB with the modem kept powered. No wake with a
  serving RSRP above -76 dBm saw a neighbor. 83% of wakes used the full 30 s,
  with a median upload latency of about 39.5 s, against 23.0 s when 2 neighbors
  came early
  ([results](research/hybrid-positioning.md#experiment-a-atceng11-neighbor-cells-on-movistar-ar)).
  The walk's cells were then looked up in HERE Network Positioning v2
  (2026-12-28), leaving out points within 100 m of the start for privacy: 16
  paired fixes, 5 of them with at least 1 neighbor, over 4 serving cells in one
  neighborhood. With `lteCatM` and the serving cell alone, 16 of 16 resolved,
  with an error against GNSS of 148.7 m median, 1,604.1 m p90, and 1,760.8 m
  maximum. With `lte`, 14 of 16 resolved, to the same coordinates, and the 2
  points about 1.6 to 1.76 km off returned HTTP 404. Adding `nmr` changed no
  result (0 of 5 with `lteCatM`, 0 of 4 with `lte`). So layer 4 works as a
  neighborhood-level fallback on this walk, far coarser than Wi-Fi, and a blind
  30 s neighbor wait is not justified for HERE alone.
  Still to do:
  - Run `bench-ceng-survey` at the 4 remaining sites: window, street, park, and
    low-density city edge. Look their cells up in HERE (`lteCatM`) as well, to
    test coverage and error outside the walk's neighborhood.
  - Look the cells up in Unwired Labs (`lte`), and measure match rate and error
    in metres against GNSS. Its documentation drops cells without a `cid`,
    which `AT+CENG` does not give for neighbors, so it may use only the serving
    cell.
  - Reconsider a second `AT+CENG?` read later in the cellular session (about 15
    to 30 s), when GNSS fails or the serving RSRP is weak, only if one of those
    lookups shows that neighbors reduce the error.
    Avoid a blind 30 s wait on every wake: it wastes radio time when the serving
    cell is strong (above -78 dBm), and gained nothing on HERE.
- **Experiment B (ESP32-S3 passive Wi-Fi BSSID scan):** measure BSSID count,
  scan duration, and current draw, indoors and outdoors, for channels 1/6/11
  (0.9 s at 300 ms per channel) versus a full 13-channel sweep (3.9 s at the
  same dwell). Both durations are dwell time only, without radio start-up. The
  scan needs `esp-radio`, which requires a heap, while the firmware's recorded
  decision is no allocation. That trade-off
  ([section 3.5](research/hybrid-positioning.md#35-firmware-cost-this-breaks-the-no-heap-rule))
  does not block the experiment, but has to be settled before the scan becomes
  a product feature. Phase 1 is on `main` (PR [#123], merged 2026-12-30) and has
  run on hardware. Phase 2 has full runs at 2 of its 4 sites and short samples
  at the other 2. The
  [plan](research/hybrid-positioning.md#experiment-b-passive-wi-fi-scan-on-the-esp32-s3)
  has four phases, followed here by the results so far:
  - **Phase 1, bench firmware:** an opt-in `bench-wifi-scan` feature in the
    board crate, with a radio-only heap and the regulatory domain set to `AR`
    (channels 1 to 13). It drops locally administered MACs and `_nomap` SSIDs
    before logging, and compares 5 settings: channels 1/6/11 at 100, 200, 300,
    and 360 ms, and 13 channels at 300 ms. It logs access point counts before
    and after the filter, boot-to-result time, RSSI range, and heap use, never
    a raw BSSID or SSID. Image size is recorded per build.
  - **Phase 2, field and power:** at least 60 scans per setting at home, in
    another building, on an urban street, and in a park. Charge is measured at
    the battery terminals, radio start-up included, if a power profiler is
    available. The winning setting is repeated in the enclosure against a body
    or a water-filled neck phantom.
  - **Phase 3, provider check in Argentina:** pair GNSS fixes with filtered
    BSSIDs on the street and in the park, never near private homes. Look them
    up in HERE with `wlan` alone and with `wlan` plus the `lteCatM` serving
    cell, and report match rate and error in metres (min, median, p90, max).
  - **Phase 4, decision:** the thresholds stay as fixed. Home seen in at least
    95% of scans at 100 mC or less adopts the three-channel check. Two or more
    usable access points in at least 80% of street and indoor scans justifies
    the Wi-Fi lookup, subject to the Phase 3 accuracy check. Only redacted
    results are committed.
  - **Results so far, partial** (2026-12-29 at home and 2026-12-30 in another
    building, both indoors, 60 scans per setting and site): 0 of 600 scans
    failed, and the driver accepted `AR` and channels 12 and 13. Two or more
    usable access points were seen in 58 of 60 scans (96.7%) at home with
    channels 1/6/11 at 100 ms, and in 60 of 60 in the other 9 combinations of
    site and setting. With 1/6/11 at 300 ms, the median was 9 usable access
    points at home and 20 in the other building, in about 0.92 s; the
    13-channel sweep gave 11.5 and 25 in about 3.9 s. The radio starts in 41 ms
    cold and 11 ms warm. The heap in use stayed at 46,940 B, with a peak of
    54,252 B of 102,400 B. The image grows by 370,672 B over `self-test`. Home
    detection was not tested: the configured BSSID did not match the 2.4 GHz
    radio, so its 0 of 60 is not a detection rate.
  - **Short outdoor samples** (2026-12-30, same firmware, below the 60-scan
    minimum): 63 scans near the center of a one-block urban park (12 to 13 per
    setting) and 16 on an urban street (3 to 4 per setting). All 79 scans had
    two or more usable access points, and never fewer than 8. With 1/6/11 at
    300 ms, the median was 17 in the park and 22 on the street, in about
    0.92 s; the 13-channel sweep gave 23 and 26 in about 3.9 s. Neither decision
    rule can be applied yet: the home rule has no valid detection rate and no
    charge, and the street sample is too short for the lookup rule
    ([every setting](docs/BENCHMARKS.md#passive-wi-fi-scan-2026-12-29-and-2026-12-30-experiment-b),
    [summary](research/hybrid-positioning.md#experiment-b-passive-wi-fi-scan-on-the-esp32-s3)).
  - **Still to do:**
    - Run the full 60 rounds on the urban street and in the park. The samples so
      far have 3 to 4 and 12 to 13.
    - Repeat the home site with the verified 2.4 GHz `BENCH_HOME_BSSIDS`, to
      settle the 95% half of the home rule, scanning the learned home channel
      first (one private check heard a strong access point on channel 5, outside
      1/6/11).
    - Repeat the winning setting in the enclosure, against a body or a
      water-filled neck phantom, and profile current and charge at the battery
      terminals, for the 100 mC half of the home rule.
    - Run Phase 3: paired samples on the street and in the park (GNSS fix,
      filtered BSSIDs with RSSI, and serving cell), looked up in HERE with
      `wlan` and with `wlan` plus `lteCatM`, to measure the real match rate and
      the error in metres in Argentina.
- **Experiment C (GNSS antenna tilt A/B):** compare the fix rate and TTFF of an
  orientation-tolerant U.FL antenna (helical or flex; chip optional) with the
  supplied 18x18 mm ceramic patch at 0, 90, and 180 degrees of tilt, with at
  least 30 cold starts per combination. Check DC continuity from center pin to
  shield before connecting any antenna: `BLDO2` feeds 3.3 V through 10 ohms
  onto the center pin of the GNSS U.FL connector, so a DC-shorted antenna would
  draw about 330 mA
  ([section 4.2](research/hybrid-positioning.md#42-hazard-the-gnss-connector-carries-33-v)).
  The result informs the H2 antenna choice. A pilot (2026-12-29, 13 forced cold
  starts at one outdoor urban sidewalk, `bench-modem-test` at `7d5767d`)
  compared the supplied patch with an external active patch (`1575.42 MHz`). The
  active patch had a fix in 9 of 9 runs, 3 per placement, with a median TTFF of
  22.0 s at 0 degrees, 32.0 s at 90 degrees in free space, and 22.0 s at 90
  degrees against a torso. The supplied patch had a fix in 3 of 3 runs at 0
  degrees, with a median of 36.0 s, and none in its only run at 90 degrees (0
  satellites in view in 120 s). Best HPA was 3.5 to 7.1 m, with no clear
  difference between the antennas. This decides nothing: `n = 3` (`n = 1` for
  the supplied patch at 90 degrees), the configurations ran as blocks over about
  half an hour instead of in rotation, and the active patch is not one of the
  experiment's three antennas
  ([every run](docs/BENCHMARKS.md#gnss-antenna-pilot-2026-12-29-experiment-c),
  [summary](research/hybrid-positioning.md#experiment-c-gnss-antenna-ab-test-at-0-90-and-180)).
  Still to do:
  - Measure the DC resistance of both antennas, which the pilot skipped.
  - Repeat the supplied patch at 90 degrees, alternating with 0 degrees and with
    the active patch, to confirm or discard its one failure.
  - Run the full matrix: at least 30 cold starts per combination, rotating
    through the antennas, with the helical and flex antennas and 180 degrees.
  - Repeat 90 and 180 degrees against a water-filled neck phantom.
  - Compare with the MAX-M10S (next item).
- **MAX-M10S and active antenna (extends Experiment C):** a five-day bench plan,
  [research/max-m10s-active-antenna-plan.md](research/max-m10s-active-antenna-plan.md),
  compares a u-blox MAX-M10S breakout and an external active antenna with the
  LILYGO's integrated GNSS: cold starts at 0 and 90 degrees and near a window,
  hot starts after a supply cut, and AssistNow assistance. Proposed only: no
  MAX-M10S has been connected, and the pilot above is only a first SIM7080G
  baseline for it. It informs the H2 receiver and antenna choices, and
  does not replace the radio decision above.
- **Cell lookup cost (extends Experiment A, layer 4):** proposed only; nothing
  is built. The 2026-12-28 walk's 60 fixes used only 4 serving cells, so a
  cache keyed on the serving cell would need 4 lookups instead of 60 if every
  wake were looked up. HERE's terms limit that cache to 24 hours by default,
  and Unwired Labs' are still unread. Two local sources would come first: a
  cell table learned from our own GNSS fixes (`cell_observations` joined to
  `telemetry`), then a self-hosted OpenCelliD copy for Argentina, once its
  coverage of Movistar's Cat-M1 cells (`722-07`) is checked. A commercial
  lookup would serve only the cells neither knows
  ([section 5.4](research/hybrid-positioning.md#54-reducing-lookups-cache-and-local-cell-data)).

#### H2: Custom PCB rev 1, antenna tuning, IP67 enclosure. `Planned` (after H1's radio decision)

(An unprinted OpenSCAD draft of a bench enclosure for the dev kit and an
18650 cell, in
[hardware/enclosure/prototype/](hardware/enclosure/prototype/README.md) from
[#19], comes before H2. It is not the H2 enclosure and meets none of the
criteria below.)

(The rev 1 motion sensor choice, a 3-axis wake-on-motion accelerometer
(`LIS2DW12` / `ADXL362`) or a low-power 6-axis IMU, also bears on the
exploratory behavioral-modeling proposal in
[research/jepa-behavior-intelligence.md](research/jepa-behavior-intelligence.md).
That proposal adds no criterion to H2.)

Acceptance criteria:

- `hardware/` contains the KiCad project (schematic and layout) and a BOM with
  manufacturer part numbers and second sources. Fab outputs are generated by a
  script (`kicad-cli`), and ERC and DRC run clean in CI.
- The assembled board meets the width and mass targets in section 1 of
  [research/hardware-research.md](research/hardware-research.md), measured on real
  units.
- LTE and GNSS antenna return loss and efficiency are measured with a VNA on a
  collar phantom, and the results are published.
- Enclosure source and STEP files are in `hardware/`. At least 3 units pass an
  IP67 immersion test (1 m for 30 min, per IEC 60529).
- The rev 1 board crate has a `board.rs` pin map checked at compile time, as
  the LILYGO one is.

#### H3: Field trials, benchmark against commercial trackers, build guide, v1.0. `Planned`

Acceptance criteria:

- A field-trial protocol (number of pets, duration, environments, owner
  consent) is committed before the trial starts.
- At least one commercial tracker rides on the same collar for the whole
  trial, following the protocol in
  [research/COMPARISONS.md](research/COMPARISONS.md#5-decisive-head-to-head-experiment-protocol).
  Published comparison: position error against a reference track, fix
  availability, alert latency from zone exit to notification, and battery life
  in Normal mode.
- Someone outside the core team builds a working collar from the build guide
  and BOM alone, and the build is documented.
- A `LICENSE` file exists at the repository root ([README.md](README.md)
  states MIT, but `main` has no license file). A `v1.0.0` tag ships with a
  CHANGELOG section, firmware image hashes, and fab outputs attached.

## Cross-track dependencies

```mermaid
flowchart LR
    subgraph t0["Track 0: Verification"]
        v1["V1: make + hermetic CI"]
        v2["V2: protocol/ vectors"]
        v3["V3: bug-injection gate"]
        v4["V4: seeded E2E sim"]
        v5["V5: TLA+ model"]
    end
    subgraph t1["Track 1: Firmware"]
        m3["M3: uplink + bring-up"]
        m4["M4: sleep + power"]
        m5["M5: modes + provisioning"]
        m6["M6: OTA + soak"]
    end
    subgraph t2["Track 2: Backend"]
        b2["B2: owner auth"]
        b3["B3: polygons + push"]
        b4["B4: ops + load bench"]
    end
    subgraph t3["Track 3: Web"]
        f2["F2: login + PWA push"]
        f3["F3: native decision"]
    end
    subgraph t4["Track 4: Hardware"]
        h1["H1: bench validation"]
        h2["H2: PCB rev 1"]
        h3["H3: field trials + v1.0"]
    end
    v1 --> v3
    v2 --> v3
    v2 --> v4
    v2 --> v5
    v2 --> m3
    m3 --> h1
    m3 --> m4
    h1 --> m4
    h1 --> h2
    m4 --> m5
    m5 --> m6
    b2 --> b3
    b3 --> b4
    b2 --> f2
    b3 --> f2
    m6 --> h3
    h2 --> h3
    b4 --> h3
    f2 --> h3
    h3 --> f3
```

Sequencing, in order:

1. **V1 and V2 first.** Every later acceptance criterion assumes one command
   per check and one protocol definition. [#13] aligned the batch wire format
   by hand and added `host-sim e2e`, so batching works end to end on the host
   today. V2 is done ([#16]): that format is now pinned by `protocol/` golden
   vectors that both sides test in CI (gap 2, closed). V1 (`make` and CI
   Xtensa) remains, because the Xtensa build is still local only (gap 3); it
   is the immediate verification priority before hardware bring-up (the M3
   hardware half and H1).
2. **The M3 host half exists; its `make e2e` gate does not.** `host-sim e2e`
   against the Compose backend landed in [#13] and runs locally; since V4
   ([#23]), `host-sim vopr` runs the same stack against Compose in CI job
   `vopr-e2e` (green on `main` from [#26] through `cf0e034`, and from
   `0f9bf2d` through `5524664`; on `6edd88a` a Docker Hub pull failed
   before it ran, gap 6). Moving it into `make e2e`
   in CI (V1), with the wire format pinned by the V2 vectors, closes the
   host half. The bring-up half of M3, and H1, wait for the board and SIM.
3. **H1 decides the radio.** Its LTE-M/NB-IoT versus Cat-1 bis decision gates
   H2. If Cat-1 bis wins, the firmware gains a second modem driver and M4's
   power numbers have to be measured again on the new radio.
4. **B2 comes before any public deployment, and is done.** Owner auth (Sign in with
   Google and Apple since [#55]) and tenant isolation are in place ([#20]),
   and the production guard refuses an insecure `SECRET_KEY_BASE` ([#20]),
   `DEMO_MODE=true` ([#25]), development sign-in, and a deployment without a
   sign-in provider. The hardening follow-up added the rate limits, the CORS
   allowlist, and the cutoff for token-less legacy collars. B3's open point
   on delivery URLs (server-side request forgery) still has to be closed
   before a public deployment.

## Keeping this file honest

- A PR that completes an item changes its tag to `Done (#N)` and adds the
  CHANGELOG entry in the same PR.
- Every number in this file or in [CHANGELOG.md](CHANGELOG.md) must be
  reproducible from a CI log or from a command given in the PR that introduced
  it. Numbers that come from a PR description rather than CI are labelled as
  such.
- Items that slip are re-scoped here, not silently dropped.

[#2]: https://github.com/lambdaclass/internet-of-dogs/pull/2
[#4]: https://github.com/lambdaclass/internet-of-dogs/pull/4
[#5]: https://github.com/lambdaclass/internet-of-dogs/pull/5
[#6]: https://github.com/lambdaclass/internet-of-dogs/pull/6
[#7]: https://github.com/lambdaclass/internet-of-dogs/pull/7
[#8]: https://github.com/lambdaclass/internet-of-dogs/pull/8
[#11]: https://github.com/lambdaclass/internet-of-dogs/pull/11
[#13]: https://github.com/lambdaclass/internet-of-dogs/pull/13
[#16]: https://github.com/lambdaclass/internet-of-dogs/pull/16
[#17]: https://github.com/lambdaclass/internet-of-dogs/pull/17
[#18]: https://github.com/lambdaclass/internet-of-dogs/pull/18
[#19]: https://github.com/lambdaclass/internet-of-dogs/pull/19
[#20]: https://github.com/lambdaclass/internet-of-dogs/pull/20
[#21]: https://github.com/lambdaclass/internet-of-dogs/pull/21
[#22]: https://github.com/lambdaclass/internet-of-dogs/pull/22
[#23]: https://github.com/lambdaclass/internet-of-dogs/pull/23
[#25]: https://github.com/lambdaclass/internet-of-dogs/pull/25
[#26]: https://github.com/lambdaclass/internet-of-dogs/pull/26
[#27]: https://github.com/lambdaclass/internet-of-dogs/pull/27
[#28]: https://github.com/lambdaclass/internet-of-dogs/pull/28
[#29]: https://github.com/lambdaclass/internet-of-dogs/pull/29
[#31]: https://github.com/lambdaclass/internet-of-dogs/pull/31
[#32]: https://github.com/lambdaclass/internet-of-dogs/pull/32
[#33]: https://github.com/lambdaclass/internet-of-dogs/pull/33
[#34]: https://github.com/lambdaclass/internet-of-dogs/pull/34
[#35]: https://github.com/lambdaclass/internet-of-dogs/pull/35
[#36]: https://github.com/lambdaclass/internet-of-dogs/pull/36
[#37]: https://github.com/lambdaclass/internet-of-dogs/pull/37
[#38]: https://github.com/lambdaclass/internet-of-dogs/pull/38
[#39]: https://github.com/lambdaclass/internet-of-dogs/pull/39
[#40]: https://github.com/lambdaclass/internet-of-dogs/pull/40
[#41]: https://github.com/lambdaclass/internet-of-dogs/pull/41
[#42]: https://github.com/lambdaclass/internet-of-dogs/pull/42
[#43]: https://github.com/lambdaclass/internet-of-dogs/pull/43
[#47]: https://github.com/lambdaclass/internet-of-dogs/pull/47
[#49]: https://github.com/lambdaclass/internet-of-dogs/pull/49
[#51]: https://github.com/lambdaclass/internet-of-dogs/pull/51
[#53]: https://github.com/lambdaclass/internet-of-dogs/pull/53
[#55]: https://github.com/lambdaclass/internet-of-dogs/pull/55
[#57]: https://github.com/lambdaclass/internet-of-dogs/pull/57
[#61]: https://github.com/lambdaclass/internet-of-dogs/pull/61
[#80]: https://github.com/lambdaclass/internet-of-dogs/pull/80
[#123]: https://github.com/lambdaclass/internet-of-dogs/pull/123
