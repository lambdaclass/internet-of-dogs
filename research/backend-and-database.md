# Backend and Time-Series Database Research

Phase 1 architecture research evaluating backend runtimes and time-series databases for the `internet-of-dogs` telemetry service.

> **Status:** working research document. The selected stack (**Elixir on the BEAM + PostgreSQL / TimescaleDB + PostGIS**) is currently validated in the [`backend/`](../backend/README.md) prototype; production transport, authentication, and scaling decisions remain open.

## 1. Workload profile and requirements

A GPS pet-tracking backend combines four distinct access patterns in one system:

1. **Append-heavy time-series telemetry:** periodic GPS fixes (`device_id`, `recorded_at`, coordinates, accuracy, speed, battery, RSSI) queried by latest fix and time-range history.
2. **Geospatial geofencing:** accurate geodetic distance and containment checks (meters on WGS 84) as each fix arrives, supporting both circular safe zones and future arbitrary polygons.
3. **Transactional relational state:** users, pets, devices, safe zones, per-zone inside/outside state machines, and boundary-crossing alerts. Concurrent or out-of-order collar uploads must be handled cleanly (deduplication by `(device_id, recorded_at)` and serialized state transitions per device).
4. **Real-time fan-out:** pushing live position updates and geofence alerts to connected mobile/web clients with low latency and automatic cleanup of dropped connections.

Running a single operational database that handles time-series, geospatial, and transactional workloads cleanly is a major advantage for an open-source, small-team project.

## 2. Time-series database comparison

We evaluated five widely used time-series and analytical databases against GPS pet-tracking requirements and BEAM ecosystem compatibility.

| Database | Time-series strengths | Geospatial & geofencing | Relational / ACID fit | BEAM integration | License |
| --- | --- | --- | --- | --- | --- |
| **TimescaleDB (+ PostGIS)** | PostgreSQL hypertables (automatic time partitioning), columnar compression (~90%), retention policies, continuous aggregates | **Best in class** via PostGIS (`GEOGRAPHY`, `ST_DWithin`, `ST_Distance`, `ST_Contains`, GiST indexes, arbitrary polygons) | **Full ACID PostgreSQL** — one database for telemetry, devices, zones, state, and alerts | **Native** via Postgrex (supervised OTP PostgreSQL connection pool) | Core hypertables: Apache-2.0; compression & continuous aggregates: Timescale License (free for apps/hosted services; restricts competing DBaaS) |
| **ClickHouse** | Extreme ingestion speed and columnar compression over billions of rows; fast analytical rollups | **Very strong** (`Point`, `Polygon`, `geoDistance`, H3/S2 spatial indexes) | OLAP-oriented; frequent `UPDATE`/`DELETE` and transactional state machines require a second OLTP database (e.g. PostgreSQL) | Via HTTP | Apache-2.0 |
| **QuestDB** | Very high append throughput, clean SQL extensions (`LATEST ON`, `SAMPLE BY`), ILP ingestion | **Limited** (geohash prefix matching via `WITHIN`; no arbitrary GIS polygons) | No `DELETE` over PGWire; autocommit semantics without full multi-statement ACID transactions; still needs an OLTP store | Partial via PGWire (driver caveats on binding/transactions) or HTTP/ILP | Apache-2.0 |
| **InfluxDB (v3)** | Purpose-built for scalar metrics and observability (Apache Arrow / DataFusion) | **Weak** (basic coordinate/tag filtering; poor polygon geofencing) | Not designed for relational domain entities or transactional geofence state | Via HTTP | MIT / Apache-2.0 (Core) |
| **VictoriaMetrics** | High efficiency for PromQL infrastructure metrics | **None** | Metrics-only store | Via HTTP | Apache-2.0 |

### Why TimescaleDB + PostGIS won for Phase 1 / MVP

- **Single database, zero dual-write complexity:** storing `telemetry` as a TimescaleDB hypertable alongside `devices`, `safe_zones`, `safe_zone_states`, and `alerts` lets telemetry ingestion, duplicate rejection (`ON CONFLICT`), geofence evaluation, state transitions, and alert creation happen inside **one ACID transaction**.
- **True geodetic math from day one:** PostGIS `GEOGRAPHY(POINT, 4326)` computes accurate distances in meters on the WGS 84 ellipsoid without hand-rolled approximations, and extends seamlessly from circular safe zones (`ST_DWithin`) to custom polygons (`ST_Contains`).
- **First-class BEAM support:** Postgrex speaks the native PostgreSQL wire protocol with an OTP-supervised connection pool, avoiding immature or HTTP-only client wrappers.
- **Clear licensing boundary:** TimescaleDB's Apache-2.0 core covers hypertables; Timescale License features (native compression, continuous aggregates, retention policies) are free for both self-hosted deployments and a project-hosted `internet-of-dogs` service (only offering TimescaleDB itself as a competing managed DBaaS is restricted).

### When alternatives would make sense

- **ClickHouse** becomes compelling only at fleet-wide analytical scale (hundreds of millions of daily points, global heatmaps, or cold archival analytics), where it would complement—not replace—PostgreSQL for transactional state.
- **QuestDB**, **InfluxDB**, and **VictoriaMetrics** were ruled out because they lack full GIS geofencing and relational ACID semantics, adding operational overhead without solving the core pet-tracking problem.

## 3. Backend runtime evaluation: Elixir on the BEAM

We selected **[Elixir](https://elixir-lang.org)** on the **Erlang/OTP (BEAM)** runtime for the backend service.

### Why BEAM fits IoT telemetry and live tracking

- **Lightweight concurrency:** each WebSocket connection, supervised background task, or future persistent collar session maps naturally to an isolated BEAM process with minimal memory overhead.
- **Supervision and fault isolation:** OTP supervision trees restart failed components cleanly without bringing down the service. For example, an OTP PubSub actor can monitor every connected WebSocket process so crashed or abruptly dropped clients are unsubscribed automatically, while HTTP ingestion continues unaffected even if the PubSub actor restarts.
- **Predictable tail latency:** preemptive scheduling and per-process garbage collection avoid stop-the-world pauses during concurrent telemetry bursts and live map updates.

### Why Elixir specifically

- **Checks before the code runs:** pattern matching, strict hand-written JSON decoders, and the compiler's gradual type checks (`mix compile --warnings-as-errors` in CI) catch many protocol, validation, and geofence state-machine bugs at build time.
- **Clean, focused web stack:**
  - **Bandit** with `WebSockAdapter`: the BEAM HTTP and WebSocket server.
  - **The Phoenix router and controllers:** explicit routing and plugs, with no views, channels, or generators.
  - **Ecto SQL with Postgrex:** the supervised PostgreSQL connection pool, used with explicit parameterised SQL and no ORM schemas.
  - **`Phoenix.PubSub`:** live fan-out to WebSocket subscribers.
- **Containerized developer workflow:** a `hexpm/elixir` builder image and a minimal `alpine` runtime stage holding a `mix release` make building, testing, and running reproducible via Docker Compose without requiring local Erlang or Elixir toolchains.

See [backend/README.md](../backend/README.md#implementation-notes) for the implementation details that clients depend on.

### Known trade-offs

- **No static type system:** Elixir is dynamically typed. The compiler's gradual type checks find some mistakes; the rest is left to the unit tests, the shared protocol vectors, and the end-to-end checks.
- **Database driver reach:** PostgreSQL has the most widely used SQL driver in the Elixir ecosystem (Postgrex, Ecto's default adapter), another practical reinforcement for choosing PostgreSQL + TimescaleDB + PostGIS.

## 4. Prototype validation

The architecture above is validated in [`backend/`](../backend/README.md) with:

- **Database:** `timescale/timescaledb-ha:pg17-all` (PostgreSQL 17 + TimescaleDB + PostGIS) with versioned, advisory-locked SQL migrations applied at startup.
- **Schema:** `telemetry` hypertable partitioned by `recorded_at` with primary key `(device_id, recorded_at)` and `GEOGRAPHY(POINT, 4326)` + GiST index; relational tables for `devices`, `safe_zones`, `safe_zone_states`, and `alerts`.
- **Transactional ingestion:** per-device row locking (`SELECT ... FOR NO KEY UPDATE`) serializes concurrent pings, deduplicates repeated timestamps, evaluates PostGIS geofences, and handles late-arriving fixes without false alerts.
- **Real-time delivery:** WebSockets fanned out by `Phoenix.PubSub` to a built-in Leaflet/OpenStreetMap live view and end-to-end collar simulator.

## 5. Scaling path and open backend questions

Items still to settle as the project moves from prototype toward hardware integration (see also [`research/hardware-research.md`](hardware-research.md)):

- **Device ingress protocol:** the prototype uses HTTP/JSON (`POST /api/v1/telemetry`) for simplicity. Battery-constrained cellular or LoRa collars will likely benefit from a compact binary or CBOR payload over UDP/CoAP, DTLS, or MQTT (or a lightweight gateway translating collar frames to the backend) to cut radio time-on-air and TLS handshake overhead.
- **Authentication and multi-tenancy:** per-device credentials (keys/tokens or client certs) for collar ingestion, plus user accounts and authorization for companion app endpoints and WebSockets.
- **TimescaleDB lifecycle policies:** configure chunk intervals, native columnar compression for older chunks, retention policies, and optional continuous aggregates for long-range history queries as telemetry volume grows.
- **Polygon geofences and hysteresis:** extend `safe_zones` from circular zones (`ST_DWithin`) to arbitrary polygons (`ST_Contains`) and add GPS-drift hysteresis / accuracy filtering to avoid noisy exit/re-entry alerts near zone borders.
- **Push notifications:** integrate mobile push delivery (APNs / FCM) triggered by `exited_safe_zone`, `entered_safe_zone`, and low-battery alerts.
- **Horizontal scaling:** when moving beyond a single BEAM node, replace the single-node PubSub actor with distributed Erlang (`pg` process groups) or an external pub/sub layer, and evaluate offloading cold historical telemetry to object storage or ClickHouse only if analytical volume warrants it.
- **Future behavioral / ML pipelines (exploratory):** if windowed IMU + GNSS data is ever collected for routine and anomaly modeling ([jepa-behavior-intelligence.md](jepa-behavior-intelligence.md)), training and inference belong in an offline or backend service that reads from TimescaleDB, not on the collar. Nothing of this exists yet, and the tracking MVP does not depend on it.
