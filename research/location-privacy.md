# Location Privacy and Home-Address Protection Research

An audit of how the `internet-of-dogs` community pet map exposes owners' home locations, and a proposed defense-in-depth design that protects homes without emptying the map of the local community it exists to build.

> **Status:** working research document. §2 audits the community map as implemented in [`backend/`](../backend/README.md) on `main` (`6edd88a`), before any of the defense below: the community code landed in [#20] (API) and [#21] (UI and simulator), and §2's `[Code]` line references are to that tree. The backend has since been reimplemented in Elixir ([backend-and-database.md](backend-and-database.md)), so links to its Gleam sources point at that commit, where they still sit under the project's former name (`backend/src/pet_tracker/`). §3 to §7 propose a defense-in-depth architecture against other users and scrapers, rolled out in three phases (§5.1).
>
> - **P0 landed in [#34]:** migration [`007_community_privacy_hardening.sql`](../backend/priv/migrations/007_community_privacy_hardening.sql), checked by [`backend/scripts/privacy_probe.py`](../backend/scripts/privacy_probe.py) `--verify` in CI `backend-e2e`. It closes V1 and V5, and the V4 and V6 items listed for P0 in §5.1.
> - **P1 and P2 are not built.** They are planned, with their product decisions confirmed in §7, and paused while work focuses on the physical device. No migration, module, test, or UI element proposed for P1 or P2 exists on the current tree unless a link to it is given.
>
> **Provenance tags:**
>
> - **`[Code]`**: behavior read from the current tree, with file and line.
> - **`[Model]`**: an analytical model with stated assumptions, such as dwelling density, GNSS error, or walking speed. `internet-of-dogs` has no field measurements of any of these. The collar has never run on a physical board ([ROADMAP.md](../ROADMAP.md), trust model), so every GNSS error figure here is an assumption.
> - **`[Literature]`**: a published result, cited in §8 and checked against the source.
> - **`[Proposed]`**: a design element that does not exist yet.
>
> **Related documents:**
>
> - [backend-and-database.md](backend-and-database.md): why the stack is Gleam, PostGIS, and TimescaleDB.
> - [power-budget.md](power-budget.md#25-home-offload-rev-1): the home-offload radio scans that §6 reuses.
> - [ROADMAP.md](../ROADMAP.md): B5 (this rollout), B2 (rate limiting, still open), B4 (retention), V3 (fail-closed mutants), and the "Enforced by construction" column of the trust model.
> - [backend/README.md](../backend/README.md): `SECRET_KEY_BASE` and the community map demo.

## Executive summary

**Verdict.** The current community map has sound foundations. Every map position goes through one sanitizing projection: a `CommunityPet` is built only from a `Snapshot`, so no hardware id, battery, configuration, safe zone, or history can leak through it. Approximate positions are deterministic per cell, so re-fetching reveals nothing new. Community events are tenant-scoped and never reach the pet's own owner's private feed. The code is honest about what it claims (see [community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/community.gleam), lines 1–32).

However, the community code has **six attack vectors** that let an authenticated adversary recover an owner's home to street-block precision, and in two cases to the exact stored GNSS fix:

| ID | Vector | Precision leaked | Severity |
| --- | --- | --- | --- |
| V1 | The SQL prefilter runs on the real location and is truncated by `LIMIT` before the handler filters projected points. A second account with one dummy collar turns `limit=1` into a membership oracle on the **real** coordinates. | The exact stored fix, in about 16–36 requests. It bypasses `fuzz()` and `SECRET_KEY_BASE` entirely. | **Critical** |
| V2 | A small, fixed, public 150 m grid. One report identifies the cell. GNSS drift near cell edges pins homes to a strip or a corner. | A 22,500 m² cell from the very first report. A strip about 24 m wide (16 % of the cell) or a corner about 24 m × 24 m (2.6 %) for homes near edges. | High |
| V3 | Walks cross known public cell edges with exact timestamps, which supports street-network inference in the style of Dhondt et al. | Narrows the doorway within the home cell. Not quantified on `internet-of-dogs` data. | Medium |
| V4 | A 40 m jitter re-drawn every 15 minutes around a fixed cell centre. | Adds no protection today. It would leak a secret grid origin to about 5 m after one night if the grid were made secret without changing it. | Low now, High as a design trap |
| V5 | "Lost" is defined as `tracking_mode == Live`, which switches to exact coordinates immediately. | The exact home fix, broadcast to every connected owner, if Live is turned on at home or left on after the pet comes home. | High |
| V6 | Sharing is on by default (opt-out), the WebSocket broadcast is global and unscoped, there is one frame per upload, timestamps are exact, and `owner_display_name` links all of an owner's pets. | The real-time "pet just left home" (absence) signal, household linkage, and cheap worldwide scraping. | High (amplifier) |

**Recommendation: a four-layer architecture** `[Proposed]` (§4):

1. **Owner-scoped asymmetric Home Privacy Zone.** The zone is 400 m in cities and up to 1,500 m in rural areas. Its centre is offset from the home by a secret random vector drawn uniformly over a disc of radius 0.55 R, which keeps at least 0.45 R of clearance from the boundary. A hysteresis band of R_in to R_out keeps GNSS drift from toggling visibility. At home, a pet leaves the street map but stays on a coarse **neighborhood roster**, so belonging survives.
2. **Decoupled Lost mode with a Home Guard.** `is_lost` becomes an explicit, confirmed, expiring state, separate from the collar's `tracking_mode`. Exact coordinates are never broadcast from inside the home zone without an explicit override.
3. **Outside-home obfuscation.** The grid is an owner-keyed secret-origin hexagonal grid of about 300 m, written in pure Gleam. Each cell has one static, owner-keyed anchor point, never re-jittered. Timestamps are coarsened to 15 minutes, publication is delayed 15 minutes, and a frame is published only when something visible changed.
4. **Materialized community projection and anti-scraping hardening.** The community read path queries only precomputed public columns, which **removes V1 by construction**. Visibility becomes opt-in (`lost_only` by default), WebSockets are scoped to the viewport, and rate limits close the open B2 gap.

The first phase (P0, §5) closes the two critical leaks, V1 and V5, without any new product surface. It materializes the projection, decouples Lost from Live, flips the default, and removes the jitter rotation and duplicate frames. P0 landed in [#34]; P1 and P2 are planned.

## 1. Product goals, threat model, and privacy objectives

### 1.1 The tension: belonging versus home privacy

The non-lost community map has real product value beyond the Lost Pet search. Owners see that there is a local pet community: the dogs they meet at the park, the regulars on their street. They feel part of it. The same community supplies the mutual aid that makes Lost mode useful: neighbors who already use the map are the people most likely to spot a lost pet.

The information that creates belonging is the information that endangers owners:

| Belonging signal | Privacy risk it carries |
| --- | --- |
| "There are pets near me, and these are them" | Where each pet sleeps, which is the owner's home address |
| "Luna is out at the park right now" | Real-time absence: the owner, and possibly the whole household, is away from home |
| "Luna and Rocky belong to Ana" | Household linkage: two pets give twice the observations of one home |
| Seeing the same pets every day | Routines: when and where the owner walks, every day |

The design goal is **not** to empty the map. It is to move every home-revealing signal to a scale (neighborhood rather than block, and coarse time rather than live) where it still creates belonging but no longer identifies a door.

### 1.2 Adversary model

| Adversary | Capabilities | Resources and auxiliary data |
| --- | --- | --- |
| **Curious neighbor or other registered user** | Opens the map, reads pins, and watches them over days | The UI only, plus local knowledge (which houses have dogs) |
| **Passive scraper** | Keeps `GET /api/v1/ws` open and periodically calls `GET /api/v1/community/pets` from any number of sessions | Unlimited storage, and days to weeks of continuous collection |
| **Active prober** | Crafts arbitrary query parameters (`limit`, bounding box, circle), uploads telemetry for its own collars, and toggles its own settings | Script-driven requests. No rate limit exists today ([ROADMAP.md](../ROADMAP.md) B2). |
| **Sybil operator** | Registers any number of accounts through `POST /api/v1/auth/register` (no email verification and no rate limit, [auth.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/auth.gleam) lines 15–35), creates devices, and uploads fixes with past timestamps | Free accounts and free fake collars. A collar is only an HTTP client with a token. |
| **Stalker, or pet or home thief** | Combines all of the above with intent toward one target | Public auxiliary data: OpenStreetMap street graphs, building footprints, cadastral parcels, residential zoning, social media, and time-of-day routines |

### 1.3 Privacy objectives

| ID | Objective | Measurable target |
| --- | --- | --- |
| G1 | **Home indistinguishability at neighborhood scale** | An adversary who sees everything the API publishes about an owner, forever, cannot narrow the home below the zone's residual area: about 15 ha at R_in = 400 m, roughly 100 or more households at the assumed densities (§4.2) |
| G2 | **No exact-coordinate oracle** | For two databases that differ only in a device's real `last_location` and agree on its published projection, every community API response and WebSocket frame is byte-identical (noninterference, test T1) |
| G3 | **Resistance to averaging and boundary inference** | The published point for a stationary pet is a deterministic function of (owner, cell). Repeated observations add zero information (T2), and GNSS drift at a boundary causes at most one visibility transition (T3). |
| G4 | **No accidental exact disclosure** | Toggling the collar's cadence (`live`) never changes what others see. Lost mode inside the home zone publishes no exact coordinate without an explicit override (T5). |
| G5 | **No live absence signal** | Non-lost publications are delayed by at least 15 minutes and carry 15-minute timestamps. Frame cadence carries no information about the collar's wake cadence (T7). |
| G6 | **Household hygiene** | All pets of one owner share one grid, one anchor per cell, and one zone, so a second pet adds no spatial information (T4) |
| G7 | **Scraping cost** | Enumerating the community worldwide requires many accounts and is rate-limited. One socket no longer receives the whole world (T8). |

### 1.4 Non-goals

This design does not protect against a compromised backend, database, or backups; a malicious operator or insider; physical compromise of a collar; or RF or BLE sniffing near the pet. Real coordinates are stored in `telemetry` and `devices.last_*` for the owner's own use and for geofencing. §6 lists the future layers that would address these, and why they are separate work.

## 2. Security and privacy audit of the current implementation

### 2.1 What exists today `[Code]`

```text
collar ──POST /api/v1/telemetry[/batch]──▶ ingest.ingest (one transaction)
           │  devices.last_lat/last_lng/last_location/last_recorded_at advanced
           │  (db/devices.gleam:281, only if recorded_at is newer or equal)
           ▼
   handlers/telemetry.publish ──▶ community.from_device_snapshot ──▶ CommunityPetUpdated
                                          (fuzz or exact)            │ pubsub: OtherOwners
                                                                     ▼
                                              every other owner's GET /api/v1/ws feed

owner ──GET /api/v1/community/pets──▶ db/community.list_visible (real location, prefilter, LIMIT)
                                       ▶ from_device_snapshot ▶ is_in_area(projected) ▶ JSON
```

- **Visibility:** `devices.map_visibility` is one of `community`, `private`, or `lost_only`. It defaults to `'community'` in [004_owners_sessions_and_community_map.sql](../backend/priv/migrations/004_owners_sessions_and_community_map.sql) (line 44), and `device.validate` uses the same default ([device.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/device.gleam), line 94). The rule `is_visible_on_community_map` is in [community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/community.gleam) (lines 132–142).
- **Projection:** `project_coordinates` (lines 200–228) returns the exact fix when `tracking_mode` is `Live` or `approximate_location` is false. Otherwise it returns `fuzz()` (lines 230–278). `fuzz()` snaps the fix to a 150 m × 150 m cell of a global grid anchored at (0°, 0°) (`cell_size_m = 150.0`, lines 239–245). It reports the cell centre plus a jitter of at most 40 m (`jitter_radius_m = 40.0`). The jitter is drawn from `HMAC-SHA256(SECRET_KEY_BASE, "<device id>:<recorded_at / 900>:<cell_y>:<cell_x>")` (lines 248–273, `fuzz_bucket_seconds = 900`).
- **Read path:** `db/community.list_visible` ([db/community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/db/community.gleam), lines 48–104) selects real coordinates. It prefilters spatially on `d.last_location`, widened by `radius_prefilter_margin_m = 200.0` for circles or `bounding_box_margin` for boxes (`dy = 0.002°`, `dx` ≥ 200 m). It then orders by `last_recorded_at DESC` with `LIMIT $3` (line 60). The handler ([handlers/community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/community.gleam), lines 19–44) projects each row and drops those whose **projected** point is outside the requested area.
- **Push path:** `handlers/telemetry.publish` ([telemetry.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/telemetry.gleam), lines 118–148) publishes `CommunityPetUpdated` after every upload that advanced `last_location`. `pubsub.matches` delivers `OtherOwners` events to every `OwnerFeed` with `include_community` ([pubsub.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/pubsub.gleam), lines 187–188), and `GET /api/v1/ws` always sets it ([ws.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/ws.gleam), line 68).
- **UI:** [community.js](../backend/priv/static/community.js) draws a dashed halo of `approximate_radius_m`, which defaults to `DEFAULT_RADIUS_M = 150` (lines 21 and 207). Lost pets get a pulsing exact pin. The tooltip and popup show `owner_display_name` (lines 130 and 144) and "Updated … ago" from `recorded_at` (line 166).

### 2.2 What it gets right

These properties should survive any redesign:

- **Private data cannot leak through the projection, by construction.** `CommunityPet` has exactly ten public fields. `to_json_has_only_public_fields_test` in [community_test.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/test/pet_tracker/domain/community_test.gleam) pins the JSON, and `pubsub.event_to_json` never emits an owner id or a token.
- **Determinism.** `fuzzing_is_deterministic_within_a_bucket_and_cell_test` checks that the same fix, and any fix in the same cell and bucket, reports the same point, so re-fetching gives an observer nothing new.
- **The position depends on the cell, not on where the pet is inside it.** The same test checks a fix about 1 m away. This is the right idea: it defeats naive averaging *toward the real fix*.
- **The visibility rule is explicit and tested** (`visibility_rule_test`, `from_device_snapshot_hides_invisible_pets_test`, `lost_pets_are_exact_test`, `community_pets_are_approximate_test`, `owners_can_opt_out_of_approximation_test`, `live_mode_bypasses_fuzzing_test`).
- **The bound is tested worldwide.** `fuzzed_points_stay_within_150_m_test` covers more than 800 fixes, including the poles and the antimeridian. `prefilter_margins_cover_every_offset_test` and `bounding_box_margin_test` prove that the prefilter is a superset, so legitimate users never miss a pet.
- **Tenant isolation.** `pubsub_test` and the CI `backend-e2e` simulators (`simulate_collar.py --verify-ws` and `simulate_community.py --verify`) check that community frames reach only other owners and carry only public fields.
- **Key hygiene.** With `APP_ENV=production`, the API refuses to start with a missing, short, or development `SECRET_KEY_BASE` ([backend/README.md](../backend/README.md)).

The vulnerabilities below come from **what the projection is allowed to depend on** (the real location in SQL, the tracking mode, and per-upload timing) and from the **geometry of the grid**, not from a missing sanitization step.

### 2.3 V1: SQL prefilter and `LIMIT` side-channel oracle (Critical) `[Code]`

**Root cause.** The handler documents the invariant "which pets are returned never depends on more than the map shows" ([handlers/community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/community.gleam), lines 15–18). That holds only if the SQL returns every candidate. But `list_visible` applies `ORDER BY d.last_recorded_at DESC, d.id LIMIT $3` **before** the handler filters projected positions ([db/community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/db/community.gleam), line 60). The set of rows that survives `LIMIT` is therefore a function of which devices' **real** `last_location` fall inside the widened prefilter:

- **Circle:** `ST_DWithin(d.last_location, center, radius_m + 200.0, false)` (lines 86–97).
- **Bounding box:** `ST_Intersects(d.last_location::geometry, ST_Expand(envelope, dx, dy))` (lines 68–85).

`limit` is any integer from 1 to `max_community_limit = 500` ([query_params.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/query_params.gleam), lines 24 and 173). `radius_m` is any value in (0, 100,000] m (line 128).

**Attack (circle variant).** Victim pet V is visible as `community`. The attacker sees its published `recorded_at` and its jittered point Q.

1. Register a second account B (`POST /api/v1/auth/register`). The query excludes only the caller's own devices (`d.owner_id <> $1`, line 55), so the dummy must belong to a different account.
2. As B, create device D (`POST /api/v1/devices`, which defaults to `community`) and upload a single fix at a chosen point C. Set its `recorded_at` to just before V's published `recorded_at`. Only future timestamps are rejected (`max_clock_skew_minutes = 5`, [telemetry.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/telemetry.gleam), lines 16 and 158–172), so any past time is accepted. D is now **older than V** and newer than nearly every other device.
3. As account A, query `GET /api/v1/community/pets?lat=C.lat&lng=C.lng&radius_m=r&limit=1` with r ≥ 150 m. D's projected point is within 146 m of C, so it always passes the handler's filter. The SQL returns the single most recent device whose **real** fix is within r + 200 m of C:
   - If V's real fix is within r + 200 m, V is returned by SQL, because it is newer than D. The handler then drops it unless V's projected point is in the circle. **D is absent.**
   - Otherwise D is returned. **D is present.**

   So "D absent" holds exactly when dist(C, P_V) ≤ r + 200 m, where P_V is V's real stored fix.
4. Binary-search r. One report reveals V's 150 m cell (§2.4), so dist(C, P_V) is known in advance to within an interval W ≤ 212 m (the cell diagonal). Each probe halves the interval:

| Variant | Unknowns | Queries per unknown, ε = 1 m | Queries per unknown, ε = 0.1 m | Total |
| --- | --- | --- | --- | --- |
| Circle (trilateration from 3 non-collinear centres; the third resolves the mirror ambiguity) | 3 distances | ⌈log₂(212/1)⌉ = 8 | ⌈log₂(212/0.1)⌉ = 12 | **24–36** |
| Bounding box (vary `max_lat`, then `max_lng`; `dy = 0.002°` is fixed, and `dx` is a public function of the latitude bounds) | 2 coordinates | ⌈log₂(150/1)⌉ = 8 | ⌈log₂(150/0.1)⌉ = 11 | **16–22** |

The bounding-box variant needs no trilateration. Because `ST_Intersects` with `ST_Expand` tests an axis-aligned box in degrees, "D absent" holds exactly when `lat_V ≤ max_lat + 0.002`. A one-dimensional binary search on `max_lat` returns V's stored latitude, and the same search on `max_lng` with the known `dx` from `bounding_box_margin` ([community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/community.gleam), lines 333–347) returns its longitude. The circle variant uses the same sphere as `ST_DWithin(..., false)`, which `community.distance_m` reproduces exactly (lines 298–310). The attacker can therefore trilaterate with the project's own code.

**What is recovered:** V's stored fix as written by `advance_last_location`, to the resolution of the binary search. That is the collar's GNSS fix, so its accuracy is the receiver's (meters). Extracting it repeatedly over a night lets the attacker also average out GNSS noise. `fuzz()`, the HMAC, and `SECRET_KEY_BASE` play no part.

**Confounders and why they do not save the victim.** Any other device newer than D whose real fix falls inside the probe region also displaces D. The attacker controls this in four ways:

- **Choose D's timestamp.** With D just older than V, only devices that uploaded since V's last fix can interfere.
- **Keep probe regions small.** r + 200 m is roughly 350 to 600 m.
- **Run within seconds.** The default collar cadences are `normal_interval_s = 300` and `stationary_max_interval_s = 1800` ([device_config.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/device_config.gleam), lines 97 and 100), so V does not move between probes.
- **Count instead of test.** A binary search on `limit` (at most 9 queries for 1 to 500) returns how many newer devices lie in the region, and that count steps by exactly one when V's real fix crosses the probe boundary.

The Sybil account is only a convenience. Any third-party pet older than V whose reported point stays inside the probe area can serve as D.

**Scope.** The oracle reaches every `community` pet and every `lost_only` pet while it is in `live` mode. The shipped UI never uses the spatial parameters (`app.js` calls `api.listCommunityPets({ limit: COMMUNITY_LIMIT })`, with `COMMUNITY_LIMIT = 200` and no area), so this is an API-only attack surface. No test covers `LIMIT` truncation: `prefilter_margins_cover_every_offset_test` proves the superset property, which protects legitimate users, but nothing checks noninterference.

**Effort:** 2 accounts, 1 fake collar, and about 16 to 36 HTTP requests per extraction, with no rate limit. **Severity: Critical.**

### 2.4 V2: small, fixed, public 150 m grid, edge ping-pong, and corner pinning (High) `[Code]` `[Model]`

**One report identifies the cell.** The grid in `fuzz()` is a public, deterministic function of the fix: rows are 150 m tall from latitude 0°, and columns are 150 m wide at the row's centre latitude (lines 239–245). The jitter is at most 40 m and the cell half-width is 75 m, so **every reported point lies inside its own cell**. `floor(reported_lat / cell_lat)` returns `cell_y`, and with the row's `cell_lng`, `floor(reported_lng / cell_lng)` returns `cell_x`. Anyone with the open-source algorithm recovers the exact cell from **one** report, without averaging and without the key. The HMAC hides only *where inside the cell the jittered point sits*, and by design that position carries no information.

**The UI overstates the privacy.** The API advertises `approximate_radius_m = 150` and the UI draws a 150 m dashed circle around the jittered point ([community.js](../backend/priv/static/community.js), line 207). That disc is π·150² ≈ 70,700 m². The real uncertainty is the 22,500 m² square cell, which is **π ≈ 3.14× smaller** than the halo suggests. The bound itself is honest: a fix is always within 106 + 40 = 146 m of its reported point.

**What a cell contains `[Model]`.** A cell is 2.25 ha, about one to two urban blocks; a Buenos Aires *manzana* is roughly 1–1.3 ha with streets. The densities below are assumptions for illustration, not measurements:

| Setting (assumed dwellings/ha) | Households in one 150 m cell | Typical meaning |
| --- | --- | --- |
| Rural (0.5) | ≈ 1 | The cell **is** the house |
| Suburban detached (10) | ≈ 22 | One street of houses |
| Urban low-rise (40) | ≈ 90 | One or two blocks |
| Urban high-rise (150) | ≈ 340 | A few buildings. The building is often identifiable even when the unit is not. |

For a targeted adversary who already knows the owner's name (shown on every pin, V6) and that they own a dog, one to a few dozen candidate doors is not protection.

**Edge proximity `[Model]`.** The fraction of a square cell of side L that lies within d of an edge is

$$f_{\text{edge}}(d) = 1 - \left(1 - \frac{2d}{L}\right)^2 .$$

Take L = 150 m and an indoor or yard GNSS drift envelope of d = 15 m (an assumption; there are no `internet-of-dogs` hardware measurements). Then **f_edge = 1 − 0.8² = 36 %**: more than a third of homes sit within 15 m of a public cell boundary. The fraction within d of *two* edges, near a four-cell corner, is (2d/L)² = **4 %**.

**Two-cell ping-pong.** Consider a home a distance δ from an edge, with fixes whose error perpendicular to the edge is roughly Gaussian with σ. Each fix lands in the neighboring cell with probability Φ(−δ/σ). Some example values:

| σ (assumed) | δ = 5 m | δ = 10 m | δ = 15 m |
| --- | --- | --- | --- |
| 5 m | 15.9 % per fix | 2.3 % | 0.1 % |
| 8 m | 26.6 % | 10.6 % | 3.0 % |
| 10 m | 30.9 % | 15.9 % | 6.7 % |

A stationary collar backs off to the 1,800 s ceiling, which gives 16 uploads in an 8 h night; 32 corresponds to one upload per 15 minutes. With 16 to 32 nightly uploads, a home 10 m from an edge with σ = 8 m shows at least one crossing on 83 % to 97 % of nights. Every crossing is visible, because the reported point moves to the neighboring cell. The attacker learns which edge the home is near and, from the observed split p̂, an estimate δ̂ = −σ·Φ⁻¹(p̂).

Even without trusting the Gaussian model (indoor multipath is biased and not stationary), "the home is within about 3σ of this edge, on the majority side" is robust. That is a strip of 150 m × 24 m = 3,600 m² (**16 % of the cell**) at σ = 8 m.

**Four-cell corner pinning.** A home near a corner alternates among up to four cells, which constrains both axes. With 3σ = 24 m the candidate area is 24 m × 24 m = 576 m², **2.6 % of the cell**, typically a single building footprint. Building footprints and parcels from OSM or cadastral data finish the job.

**Severity: High.** The home cell is disclosed by default to every user, and about a third of homes leak a sub-block strip.

### 2.5 V3: boundary-crossing and street-network endpoint inference (Medium) `[Literature]` `[Model]`

Dhondt et al. (CCS 2022) showed that endpoint privacy zones in fitness apps can be defeated even when the zone centre is randomly shifted. Their attack combines three inputs: the **entry points** where tracks cross into the zone, the **OSM street grid**, and the **distance** each activity covered inside the zone (leaked in activity metadata). A regression over many activities then predicts the protected location. On 1.4 million Strava activities they located the protected location for **up to 85 %** of 200 m zones and **55 %** of 1 km zones, with a median error of 15 m (inner-distance scenario, 200 m radius).

On the current tree, every walk gives a sequence of (public cell, exact `recorded_at`) pairs at the moving cadence (`normal_interval_s = 300` by default):

- **The first report outside the home cell names the exit edge.** The pet entered one of up to 8 neighbors (4 across an edge, 4 across a corner). The OSM street graph says which streets cross that edge.
- **Many walks give many entry gates.** These are the same "entry gates" Dhondt et al. fit their regression to. Elapsed time multiplied by an assumed walking pace (1.2–1.5 m/s) is a coarse stand-in for their leaked distance.
- **Combining the two narrows the doorway.** Shortest paths from candidate doorways in the home cell to the observed exit edges, consistent with the timing, narrow the doorway within the cell, and combine with the V2 strip.

**Calibration.** `internet-of-dogs` publishes no distances, which is the input Dhondt et al. found most damaging. Timing at a 300 s cadence quantizes distance to about 360–450 m, and the departure moment is unknown to within one upload interval. We have **not** quantified V3 on `internet-of-dogs` data. Treat the Strava figures as an upper reference, not a prediction.

V3 matters less for today's leak, since V1 and V2 already give more. It matters more for the redesign: **after** the home is hidden in a zone, where walks appear and disappear around the zone is the main residual signal (§4.7).

**Severity: Medium.**

### 2.6 V4: 15-minute jitter averaging (Low today; High as a design trap) `[Code]` `[Model]`

The jitter is redrawn for every 15-minute bucket (`fuzz_bucket_seconds = 900`) around a **fixed** cell centre, uniformly on a disc of radius R = `jitter_radius_m` = 40 m (`r = R·√u`, θ = 2πv, lines 269–273). `fuzzed_points_are_spread_out_test` asserts exactly this: more than 45 distinct points in 50 buckets.

**Convergence.** For a uniform disc of radius R, E[r²] = R²/2, so each coordinate has variance R²/4. The mean of N independent reports has per-coordinate variance R²/(4N) and radial RMS error

$$\text{RMS}_N = \sqrt{2\cdot\frac{R^2}{4N}} = \frac{R}{\sqrt{2N}} = \frac{R/\sqrt{2}}{\sqrt{N}} .$$

| Observation window (assumed uploads in distinct buckets) | N | RMS error of the centre estimate |
| --- | --- | --- |
| One 8 h night at the 1,800 s stationary ceiling | 16 | 40/√32 = **7.1 m** |
| One 8 h night with an upload in every bucket | 32 | 40/√64 = **5.0 m** |
| One week of nights | 112–224 | **2.7–1.9 m** |

**Why it is harmless today.** The cell centre is public: one report already gives it (§2.4). Averaging recovers nothing new, and the jitter adds **zero** long-term uncertainty. Its only effect is cosmetic.

**Why it is a trap.** The obvious fix for V2 is to make the grid origin secret. If that fix keeps the per-bucket re-jitter, averaging one night of reports from one stationary cell returns the **secret** cell centre to about 5 m. Since every cell is a translate of one lattice, a single recovered centre reveals the whole secret offset. The secret origin is defeated within a night.

This is the same lesson Dhondt et al. report for "noisy" and "shifted" distances (their C2 and C3): fresh random noise per observation averages out across observations. The fix is to make the displayed point a **static** function of (owner, cell), with no time input (§4.4).

**Severity: Low on the current tree. High as a pitfall for the redesign.**

### 2.7 V5: accidental exact-home disclosure through Live-mode coupling (High) `[Code]`

`from_device_snapshot` defines `is_lost = snapshot.tracking_mode == Live` ([community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/community.gleam), line 174). `project_coordinates` returns the exact fix for `Live, _ | _, False` (line 210). `PATCH /api/v1/devices/:id/config` calls `publish_community_change` whenever `tracking_mode` changes ([devices.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/devices.gleam), lines 149–152 and 186–216). That function rebuilds the snapshot from the **last stored fix** and publishes `CommunityPetUpdated` with exact coordinates to every other owner's feed **at the moment of the toggle**, before the collar has even woken.

Three situations leak the exact home:

1. **Testing Live at home.** "Live (Lost Pet)" is a one-click segmented button with no confirmation ([app.js](../backend/priv/static/app.js), lines 68 and 1059–1078). It is also the only high-frequency cadence (`live_interval_s = 30` by default, [device_config.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/device_config.gleam), line 98), so owners will use it for reasons other than a lost pet.
2. **The pet comes home while still in Live.** A found pet brought home with Live still on broadcasts its exact position every 30 s.
3. **A `lost_only` pet toggled at home.** It appears on the map for the first time at its exact home coordinates.

**The same root cause applies to `approximate_location = false`.** Exactness follows a mode flag, not a place. Owners can choose exact community sharing ([app.js](../backend/priv/static/app.js), `sharingConfirmation`: "shared with the community at its exact location"). Two of the demo pets in `simulate_community.py` do. Every upload, including every night at home, is then broadcast exactly. It is a consented setting, but nothing tells the owner that it includes the home.

**One event is enough.** WebSocket frames go to every connected owner (V6), and a passive scraper keeps them forever. The disclosure is irreversible.

**Effort:** none (passive). **Precision:** the exact stored fix. **Severity: High.**

### 2.8 V6: opt-out default, global WebSocket fan-out, cadence leakage, multi-pet correlation, and absence (High, amplifier) `[Code]`

Six weaknesses compound:

1. **Opt-out default.** `map_visibility DEFAULT 'community'` (migration `004`, line 44) and `option.unwrap(map_visibility, sharing.Community)` ([device.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/device.gleam), line 94). A new collar is usually set up at home, so its first fixes are published from home before the owner has seen a sharing setting.
2. **Global, unscoped fan-out.** `OtherOwners` events reach **every** `OwnerFeed(include_community: True)` subscriber ([pubsub.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/pubsub.gleam), lines 187–188). One WebSocket from one account receives every community update worldwide, as it happens. The socket ignores client messages other than `"ping"` ([ws.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/ws.gleam), lines 261–262), so there is no subscription scope to narrow it. REST adds `Anywhere` queries of up to 500 pets ([query_params.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/query_params.gleam), line 24). Nothing is rate-limited (B2).
3. **One frame per upload, even when nothing visible changed.** `publish` emits `CommunityPetUpdated` whenever ingestion *advanced* `last_location` ([telemetry.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/telemetry.gleam), lines 133–145). The condition is "this fix is newer", not "it moved" ([devices.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/db/devices.gleam), line 295). The frame cadence therefore mirrors the collar's wake cadence: about 300 s when moving, backing off to 1,800 s when stationary. That classifies the pet as **resting or moving** even while the published cell is unchanged.
4. **Exact `recorded_at`.** Every frame carries the fix's exact timestamp (`CommunityPet.recorded_at`, which the UI renders as "Updated 14 s ago").
5. **Absence inference.** Points 2 to 4 together give a real-time signal: the pet left its night cell at 19:02 and is moving. For a dog that is walked by its owner, that means **the household is probably out for the next 30 to 60 minutes**. Leaving does not prove the house is empty, but it is the signal a burglar wants, and it arrives within seconds.
6. **Multi-pet correlation and identity.** `owner_display_name` (free text, 1 to 60 characters, often a real full name) appears on every pin and frame. Two pets with the same owner name in the same cell every night are one household:
   - Each pet adds independent GNSS drift. That doubles the ping-pong samples (V2) and gives a second V1 target.
   - The current `device_id`-keyed HMAC adds no extra leak today, because the jitter is already uninformative. It **would** leak under a per-device secret grid: the intersection of two independently offset cells is smaller than either cell. That is why §4 keys everything by `owner_id`.
   - Owner name, pet name, and home cell together are enough to find the person on social media.

   **There is also no freshness cutoff.** `list_visible` has no bound on `last_recorded_at`, so a collar that dies or is switched off at home keeps its home cell on the map indefinitely.

**Effort:** 1 account and 1 socket. **Severity: High.** V6 makes V2 and V5 cheap to exploit at scale and adds an absence signal of its own.

### 2.9 Vulnerability matrix

| ID | Vector | Code location | Attacker effort | Precision leaked | Impact | Severity |
| --- | --- | --- | --- | --- | --- | --- |
| V1 | Real-location prefilter + `LIMIT` membership oracle (circle and bounding box) | `db/community.gleam` `list_visible` (lines 48–104; `LIMIT` at line 60); `handlers/community.gleam` `list` (lines 19–44); `community.radius_prefilter_margin_m`, `bounding_box_margin`; `query_params` `limit` 1–500 | 2 accounts, 1 fake collar, 16–36 requests, seconds | Exact stored GNSS fix | Home address, and the location at any time of day | **Critical** |
| V2 | Public 150 m square grid; the cell is recoverable from one report; edge and corner drift | `community.gleam` `fuzz` (lines 230–278), `cell_size_m = 150.0`, `approximate_radius_m = 150` | Passive, 1 report (cell); about 1–7 nights (strip or corner) | 22,500 m² cell; about 3,600 m² strip (36 % of homes within 15 m of an edge); about 576 m² corner (4 %) | Street block; in rural or edge cases, the house | High |
| V3 | Exit-edge and street-graph regression over walks | Same grid + exact `recorded_at` in `CommunityPet` | Passive, weeks of walks, OSM | Narrows within the home cell (not quantified here) | Doorway refinement; the main residual after a zone exists | Medium |
| V4 | Per-15-minute re-jitter around a fixed centre | `fuzz` (lines 248–273), `fuzz_bucket_seconds = 900`, `jitter_radius_m = 40.0` | Passive, 1 night | Cell centre to 5.0 m (N = 32) | Nothing beyond V2 today; defeats any future secret origin | Low now / High as trap |
| V5 | `is_lost` ≡ `tracking_mode == Live` → exact, broadcast on toggle | `community.gleam` (lines 174, 210); `handlers/devices.gleam` `update_config` (lines 149–152), `publish_community_change` (lines 186–216); `app.js` `setTrackingMode` | Passive (wait for a toggle) | Exact stored fix | Permanent exact home disclosure to all connected owners | High |
| V6 | `'community'` default; global `OtherOwners` fan-out; frame per upload; exact timestamps; `owner_display_name`; no freshness cutoff | Migration `004` line 44; `device.gleam` line 94; `pubsub.gleam` lines 187–188; `ws.gleam` line 68; `handlers/telemetry.gleam` lines 133–145 | 1 account, 1 socket | Real-time movement state, household linkage, identity | Live absence signal; worldwide scraping; doxxing | High (amplifier) |

## 3. Geospatial privacy literature and design space

### 3.1 What the literature teaches `[Literature]`

- **Centered circular privacy zones fail (Hassan, Hussain, and Bates, USENIX Security 2018, as summarized by Dhondt et al.).** Activity endpoints lie on the zone boundary, so fitting a circle to them recovers its centre, which was the protected location. The proposed countermeasures were larger radii, noise at the zone boundary ("fuzz EPZ intersection points"), and **spatial cloaking**: shifting the zone centre randomly. Dhondt et al. report Hassan et al.'s success rate as 84 % globally and 44 % for 1 km radii.
- **Shifted zones still fail when other side channels remain (Dhondt et al., CCS 2022).** The attack is summarized in §2.5. Their six countermeasures:
  - C1, **generalization** (rounding distances), was the most effective. Success "fully breaks down" at about 500 m of rounding.
  - C2 (noisy distances) and C3 (shifted distances) *average out* across activities.
  - C4, **truncation** (removing the in-zone portion entirely), thwarts the attack.
  - C5 (larger radii) helps but costs usability.
  - C6 (complex or irregular zones) only slows the zone-identification step.

  Two further findings shape §4. **Regenerating a zone can help the attacker**, because each new boundary yields new entry gates. **Automatic zone detection** already exists in practice: Map My Tracks detects regular start and finish points and applies a zone by default.
- **Geo-indistinguishability (Andrés et al., CCS 2013).** A mechanism K is ε-geo-indistinguishable if K(x)(S) ≤ e^{ε·d(x,x′)} K(x′)(S) for all locations x, x′ and output sets S. This is differential privacy scaled by distance. The **planar Laplace** mechanism, with density ∝ e^{−ε·d(x₀,x)}, achieves it and is cheap to sample in polar coordinates.
- **Optimal mechanisms (Bordenabe, Chatzikokolakis, and Palamidessi, CCS 2014).** Given a prior over locations and a geo-indistinguishability level, a linear program yields the utility-optimal mechanism. A spanning-graph approximation cuts the constraints from cubic to quadratic. It needs a discretized region and a prior, which is heavy machinery for this project.
- **iNaturalist geoprivacy.** An "obscured" observation's coordinates are replaced with a random point inside a **0.2° × 0.2°** cell (about 500 km² at the equator) that contains the true location. Its documentation acknowledges that locations can still be guessed by **interpolating from the same user's open observations made at a similar time**, the analog of inferring a home from walks. It does **not** discuss cell-edge or corner effects. The corner and edge analysis in §2.4 is ours.
- **Uber H3.** H3 is a fixed, public, global hierarchy of hexagons (and 12 pentagons per resolution), where each cell is 1/7 of the area of its parent. The current documentation lists average hexagon area and edge length as: res 7, 5.161 km² and **1.406 km**; res 8, 0.737 km² and **0.531 km**; res 9, 0.105 km² and 0.201 km. Edge lengths are computed exactly only up to res 6 and extrapolated finer. The older v3 tables listed res 7 and res 8 edges as 1.22 km and 0.461 km. H3 is implemented in C. From the BEAM it would need a NIF or the `h3-pg` PostgreSQL extension, and we have not checked whether `timescale/timescaledb-ha:pg17-all` ships the latter.

### 3.2 Candidate mechanisms

**M1: Asymmetric home privacy zones (suppression or neighborhood anchor).**

- *Version 1 (centered circle):* trilateration from boundary crossings recovers the centre, which is the home. Rejected.
- *Version 2 (asymmetric):* the centre is offset by a secret random vector whose length is bounded so the home keeps a guaranteed **clearance** from the boundary. Edge **hysteresis** (R_in to enter the hidden state, R_out > R_in to leave it) absorbs GNSS drift, and a **nighttime home-cluster detector** catches owners who never set a zone. Inside the zone the pet is either *suppressed* from the street map, or shown at a *neighborhood anchor* (one coarse point per neighborhood).

Suppression with a separate ambient roster (M4) is better for privacy than an anchor. An anchor near the home, repeated nightly, is itself a coarse home marker.

**M2: Owner-keyed secret-origin hexagonal grid with static cell anchors.**

- **Why hexagons.** Each vertex is shared by 3 cells, not 4, so there is no four-way corner where small drift alternates among four cells. Every neighbor shares an edge, and all neighbor centres are equidistant (√3·R_hex). At equal area A, a regular hexagon's perimeter is √(8√3)·√A ≈ 3.722√A against 4√A for a square, which is **6.9 % less boundary**. By the Cauchy–Crofton relation, the expected number of boundary crossings per unit path length scales with boundary length per unit area, so crossings drop by about 7 %. That is a modest gain. **The larger wins come from the secret origin and the static anchor, not the shape.**
- **Why the key is `owner_id`, not `device_id`.** All pets of a household then share one lattice and one anchor per cell. Independently offset per-device grids would let the intersection of two pets' cells localize the home more tightly than either cell (V6).
- **Why the anchor must be static.** If the representative point is redrawn per time bucket, averaging recovers the secret cell centre and with it the whole lattice offset (V4).

**M3: Geo-indistinguishability (planar Laplace) with sticky noise.** The density is smooth with no hard borders, so there are no edges to ping-pong across, and the guarantee is formal. With ε = ln 4 / 200 m ≈ 0.00693 m⁻¹ (likelihood ratio ≤ 4 within 200 m), the radial displacement r follows Gamma(2, 1/ε):

| Quantity | Value |
| --- | --- |
| Mean displacement 2/ε | 289 m |
| 95th percentile | 684 m |
| 99th percentile | 958 m |
| RMS of the mean of 32 fresh draws, (1/ε)·√(6/N) | 62 m |
| Privacy level after N reports of the same location | N·ε (likelihood ratio 4^N within 200 m) |

The heavy tail puts 1 pin in 20 more than 684 m away, which may land across a river or highway. **Sticky noise** reuses one noisy point until the pet moves more than some distance d. That stops composition within a stay, but a home is revisited every night. Unless the noise is keyed to *the place*, which reintroduces a grid, every night is a fresh draw. On its own, M3 does not protect a home that is observed indefinitely. It could replace M2 for walks, at the cost of the tail and of deriving an ε budget per owner.

**M4: Ambient community presence designs (belonging without exposing homes).**

- **Neighborhood roster or macro-area presence.** At home inside the zone, the pin is suppressed from the street map. The pet still appears in a **Neighborhood** panel: for example, "14 pets in Palermo", with names and photos and when each was last seen out and about. The macro-area is derived once from the zone's **offset** centre: a named neighborhood polygon, or a coarse hexagon of about 1.4 km edge, similar to H3 res 7. Because it is static, it does not flicker at macro-area boundaries.

  The roster must carry **no live home state**. "Luna is relaxing at home right now" is an occupancy signal; "Luna · neighbor · at Parque Las Heras this week" is belonging without timing. Pets appear on the *map* only when out on walks, beyond the zone.
- **Park and public-POI snapping.** When a walk's published cell contains a public park or plaza (from OSM `leisure=park` and `leisure=dog_park`), show the pet at the park's centroid ("Luna is at Parque Centenario"). This is the most belonging-rich signal available, since parks are where neighbors actually meet, and it reveals a public place rather than a path. Snapping must apply only outside the zone, so that a "home park" next door does not become a home marker.
- **Ephemeral walk aliases or persistent pet profiles.**

  | Option | Strength | Cost |
  | --- | --- | --- |
  | **Ephemeral aliases** (a new random id and name per walk) | Maximize trajectory unlinkability: no routine can be built | Destroy belonging, because nobody can recognize "Luna" |
  | **Persistent profiles** | Maximize recognition and community | Link every walk into a routine |

  **Reconciliation:** keep persistent names, and make what is linkable safe to link. The home is suppressed (Layer 1), walk positions are coarse static anchors (Layer 3), and times are coarse and delayed (Layer 3). Routines then degrade to "walks somewhere in this 0.2 km² hexagon most mornings", which is about what a neighbor would know anyway. Aliases remain an optional per-walk "incognito walk" switch.

**M5: k-anonymous activity heatmaps.** Publish counts of *distinct owners* per hexagon (H3 res 8 or res 9, or the pure-Gleam equivalent with a public origin) per day. Suppress any cell with fewer than **k ≥ 5** distinct owners, and publish after the window closes. Heatmaps convey "this is a doggy neighborhood" and where to meet people, with no individual trajectory. Two caveats: differencing across overlapping windows must be blocked (fixed windows only, no ad-hoc queries), and home zones must be excluded from the input, or a dense residential cell becomes a home marker.

### 3.3 Comparison matrix

| Mechanism | (a) Home-address resistance | (b) Boundary and averaging resistance | (c) Community and belonging UX | (d) Lost-mode compatibility | (e) Gleam + PostGIS complexity |
| --- | --- | --- | --- | --- | --- |
| *Baseline: current 150 m public grid + 15-minute jitter* | Weak (cell from 1 report) | Weak (edges, corners, V1) | Good (pins near homes) | Couples Lost to Live (V5) | Exists |
| **M1** Asymmetric home privacy zone + hysteresis + night detection | **Strong** (about 15 ha residual at 400 m) | Strong with hysteresis; residual is zone reconstruction from entries and exits | Neutral alone (homes vanish); good with M4 | Needs a Home Guard (Layer 2) | Low: one table, distance checks already in PostGIS and `community.distance_m` |
| **M2** Owner-keyed secret hex grid + static anchors | Medium alone (cell-level); strong for walks | **Strong** (no averaging gain, secret edges, 3-way vertices) | Good (pets visibly out in the neighborhood) | Bypassed when lost | Low to medium: about 100 lines of pure Gleam, no NIF |
| **M3** Planar Laplace, sticky | Weak for a home observed indefinitely (composition) | Strong on edges; weak against repeated stays | Poor in the tail (pins across rivers) | Bypassed when lost | Medium: sampling is easy, the ε budget per owner is not |
| **M4** Neighborhood roster + POI snapping (+ optional aliases) | **Strong** (roster is static and macro-area; snapping is public places) | Strong (static, no timing) | **Best** (recognition, parks, "who lives around here") | Independent | Medium: needs neighborhood and POI data (OSM extract or H3) |
| **M5** k-anonymous heatmaps | Strong if homes are excluded and k ≥ 5 | Strong with fixed windows | Good ambient signal, no individuals | Independent | Medium: a scheduled aggregate, possibly a TimescaleDB continuous aggregate |

No single mechanism meets G1 to G7. M1 protects the home, M2 protects walks, and M4 and M5 carry belonging. That combination is §4.

## 4. Recommended defense-in-depth architecture for `internet-of-dogs` `[Proposed]`

### 4.1 Overview

| Layer | Protects | Mechanism | Closes |
| --- | --- | --- | --- |
| **1. Home Privacy Zone** | The home, at rest | Owner-scoped asymmetric zone, hysteresis, night-cluster fallback, neighborhood roster | V2, V3 (home end), V6 (absence while at home) |
| **2. Lost mode and Home Guard** | The home, during emergencies | Explicit `is_lost` state with confirmation, TTL, and scope; no exact broadcast from inside the zone | V5 |
| **3. Outside-home obfuscation** | Walks and routines | Owner-keyed secret hex grid (pure Gleam), static anchors, 15-minute coarse time, 15-minute delay, change-only frames | V4, V6 (cadence and absence) |
| **4. Materialized projection and hardening** | The API surface | `community_*` columns as the only read source; opt-in default; viewport-scoped WebSockets; rate limits; household hygiene | V1 (by construction), V6 (fan-out, default, linkage) |

### 4.2 Layer 1: asymmetric owner-scoped Home Privacy Zone

**Scope.** One zone per **owner**, shared by all their pets, stored in a new `owner_privacy_zones` table. It is not a safe zone. Today's `safe_zones` are per device and carry alert semantics, and their centre is the owner's exact chosen point ([safe_zone.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/safe_zone.gleam)). The UI may *prefill* the home point from a safe zone named "Home", but only the offset centre is stored.

**Radius by density.** Recommended defaults are **400 m** urban, **600–800 m** suburban, and **up to 1,500 m** rural, configurable. The worst case assumes the attacker reconstructs the zone exactly. The algorithm is public, so the home is then known to lie in the disc of radius 0.55 R around the centre (the offset below), an area of π·0.55²·R² ≈ 0.950 R². `[Model]` households in that residual area, at the densities assumed in §2.4:

| R_in | Residual area | Rural (0.5/ha) | Suburban (10/ha) | Urban low-rise (40/ha) | Urban high-rise (150/ha) |
| --- | --- | --- | --- | --- | --- |
| *Today's cell (for comparison)* | 2.25 ha | 1 | 22 | 90 | 340 |
| 400 m | 15.2 ha | 8 | 152 | 608 | 2,281 |
| 600 m | 34.2 ha | 17 | 342 | 1,368 | 5,132 |
| 800 m | 60.8 ha | 30 | 608 | 2,433 | 9,123 |
| 1,500 m | 213.8 ha | 107 | 2,138 | 8,553 | — |

The defaults aim for roughly 100 or more households even in this worst case. In practice, reconstructing the zone from coarse, delayed hexagon anchors (Layer 3) is much less precise than this bound assumes.

**Secret offset centre.**

- Sample θ ~ U[0, 2π) and d = 0.55 R_in·√U, with U ~ U[0, 1). This is uniform by area over the full disc d ∈ [0, 0.55 R_in]. The centre is home + (d, θ).
- The home keeps a clearance from the boundary of at least R_in − 0.55 R_in = **0.45 R_in** (**180 m** at 400 m, 270 m at 600 m, and 675 m at 1,500 m).
- **Why the full disc, not an annulus.** Excluding the inner disc, that is, sampling d from the annulus [0.25 R_in, 0.55 R_in], is a common heuristic: it guarantees that the home is never at the centre, which defeats the naive "the home is at the centre" guess that broke centered zones. It is strictly worse against an algorithm-aware (Bayesian) adversary. The algorithm is public (Kerckhoffs's principle), so the adversary excludes the inner disc too, and the residual area shrinks to π(0.55² − 0.25²)R² ≈ 0.754 R², a free 20.7 % reduction with no gain in clearance (both keep at least 0.45 R_in). For that clearance, the uniform disc gives the largest possible residual area (26 % more than the annulus), and it rarely puts the centre on the home: at R_in = 400 m the chance of landing within 25 m of it is (25/220)² ≈ 1.3 %. The annulus wins only on the expected distance from the adversary's best single guess, the centre, to the home (0.42 R against 0.37 R, or 168 m against 147 m at 400 m), and both are far larger than a door.
- The home point the owner entered is used once and **not stored**.
- The centre is persistent. It is regenerated only on an explicit request or a home move, never per query. Dhondt et al. found that regeneration gives the attacker new entry gates.

**Hysteresis state machine (per device).** R_out = R_in + 100 m. A fix *outside* means a distance from the offset centre greater than R_out.

```text
            dist ≤ R_in  (any single fix, or accuracy_m > 50 m, or no fix yet)
   ┌──────────────────────────────────────────────────────────────┐
   ▼                                                              │
HIDDEN ──(fix outside R_out; streak := streak + 1)──▶ HIDDEN ──(streak ≥ 2)──▶ VISIBLE
   ▲  (any fix with dist ≤ R_out resets streak := 0)                           │
   └────────────────────────────── dist ≤ R_in ────────────────────────────────┘
```

- **Entering the hidden state is immediate and fails closed.** A single fix within R_in, a fix whose reported `accuracy_m` (optional in the protocol, [telemetry.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/telemetry.gleam)) exceeds 50 m, or an unknown state all mean hidden.
- **Leaving needs 2 consecutive fixes beyond R_out.** Between R_in and R_out the state does not change. A pet hovering at R_in ± 15 m can cause at most one visible-to-hidden transition and never a hidden-to-visible one. The home's 0.45 R_in clearance means no plausible indoor drift reaches R_in at all.
- **Stale fixes are ignored.** Collars buffer fixes on flash and upload them in batches that can arrive late or out of order. Today the telemetry handler sorts each batch oldest first before `ingest.ingest` processes it (`telemetry_batch.in_chronological_order`, [telemetry_batch.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/telemetry_batch.gleam), lines 77–108; called from [handlers/telemetry.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/telemetry.gleam), line 64). The geofence and battery state machines skip a fix older than their stored `updated_at` ([geofence.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/geofence.gleam) `decide`, lines 37–50; [battery.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/battery.gleam) `decide`, lines 83–105). The zone state follows the same pattern with a new `devices.privacy_zone_updated_at`: the `recorded_at` of the newest fix the state machine evaluated, matching `safe_zone_states.updated_at` and `devices.battery_tier_updated_at`. A fix with `recorded_at <= privacy_zone_updated_at` changes neither the state nor `outside_streak`. A delayed batch of walk fixes that arrives after the pet is home therefore cannot make it visible or count toward the 2-fix streak. The guard is deliberately stricter than the geofence and battery ones, which treat an equal timestamp as current, so that one instant can never count twice toward the streak. In practice, the `(device_id, recorded_at)` primary key on `telemetry` already drops such duplicates before evaluation.

**Fallback: automatic nighttime home-cluster detection.** Suppose an owner enables `community` without a zone, or a device migrated from `004` is still `community`. Then:

- Over a rolling 7 nights, take fixes between 00:00 and 05:00 local solar time. Local solar time is approximated from longitude at 15° per hour, which is good to about ±1 h and enough here. Owners have no stored time zone.
- If at least 4 nights have their median fix within 100 m of each other, propose that point as home: "We noticed Luna spends nights around here. Protect your home?"
- Until the owner answers, apply a zone at the default radius automatically. **Fail closed:** a `community` pet whose owner has no zone, detected or chosen, is hidden from the street map.

**Belonging while at home.** When a device enters the hidden state, its street-map pin is removed with a `community_pet_removed` frame, delayed like any other non-lost frame (Layer 3). The pet stays in its owner's **Neighborhood** roster:

- The macro-area is chosen once from the offset centre (a named neighborhood or a hexagon of about 1.4 km edge).
- The roster shows only membership, never live state, and never street coordinates or wake timestamps.
- A roster with fewer than 5 owners merges into the parent area (7× larger for H3 res 6 versus res 7), so a sparse rural roster does not pin a farm.

### 4.3 Layer 2: decoupled Lost mode and Home Guard

**Decoupling.** `tracking_mode` (`normal`, `live`, or `eco`) goes back to being what it is in the protocol: the collar's wake cadence. Lost becomes explicit state on `devices`: `is_lost`, `lost_since`, and `lost_expires_at`.

- Marking a pet lost requires a confirmation dialog and, as a side effect, sets `tracking_mode = live`.
- Using `live` without marking the pet lost is private high-cadence tracking. It changes nothing on the community map.
- `is_visible_on_community_map(map_visibility, is_lost)` and the choice between exact and approximate positions both read `is_lost`, never `tracking_mode`.

**Home Guard.**

- **Activation inside the zone.** If the device's zone state is hidden when `is_lost` is activated, the UI warns: "Luna's last position is inside your Home Privacy Zone. Sharing its exact location would reveal your home." The server **holds** exact publication until the hysteresis reports the pet visible (2 fixes beyond R_out). The pet is listed in the meantime as "Lost near <neighborhood>", with no coordinates.
- **Explicit override.** The owner can override after the warning. This matters: many lost pets are found close to home, and a 400 m zone hides exactly the area where neighbors could help. The override is per incident and logged.
- **Auto-pause on return.** If a lost pet re-enters R_in, exact publication stops immediately: the pin is removed and the pet falls back to the hidden state. The owner is notified: "Looks like Luna is back home. Lost mode paused." One tap resumes it.

**Scope and lifecycle.**

- `lost_expires_at = lost_since + 24 h`, renewable with one tap. On expiry, exact publication stops and the owner is asked to renew.
- Lost pets reach only viewers whose subscribed viewport or query area is within **25 km** of the pet's published point (Layer 4).
- Optional **rescue links**: signed, revocable, expiring tokens, valid only while lost, that show the exact live position read-only to people without accounts (flyers, neighborhood chats).

### 4.4 Layer 3: outside-home obfuscation (walks and parks)

Layer 3 applies only when a pet is `community`, not lost, and visible under Layer 1, which means it is beyond the zone.

**Spatial: an owner-keyed secret-origin hexagonal grid in pure Gleam.**

- Derive a location subkey k_loc = HMAC-SHA256(`SECRET_KEY_BASE`, `"community-location-v1"`) for domain separation. The per-owner lattice offset is HMAC(k_loc, `"grid:" <> owner_id`), mapped to a point in the hexagon's fundamental domain.
- Project with a local equirectangular projection around a per-owner reference latitude φ₀ (the zone centre's latitude): x = R_E·cos φ₀·Δλ, y = R_E·Δφ. At 100 km from φ₀ = −34.6° the east–west scale error is about 1 %.
  - **Scale drift far from home.** The true east–west size of a cell scales as cos φ / cos φ₀: 10° of latitude poleward of φ₀ = −34.6°, cells are about 13.5 % narrower (a modest privacy loss at mid-latitudes, which grows large only near the poles), and 10° equatorward they are about 10.5 % wider, which puts the real fix up to about 663 m from its anchor, beyond the 600 m `approximate_radius_m` below. If such trips must keep that bound, either pad `approximate_radius_m` by a constant per-owner margin for the worst stretch, 1/cos φ₀ at the equator (729 m here), or re-reference the projection by latitude band; do not publish a per-fix radius, because its changes would trace latitudes tied to φ₀.
- Convert to axial hexagon coordinates (q, r) with the standard cube-rounding algorithm.
- **The recommended size is R_hex (circumradius) = 300 m**, a cell of 0.234 km², or 10.4× today's cell. The alternative is 400 m (0.416 km²).
- **Why pure Gleam rather than H3.** The code is about 100 lines using only `gleam/float` and the `math` externals that [community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/community.gleam) already declares (`sin`, `cos`, `pi`). It needs no NIF, no C extension, and no change to the Docker image. H3 would bring a **public** global grid (the same class of edge exposure as today, only with larger cells), a C dependency (a NIF or `h3-pg`), and pentagon edge cases. H3's strength is standard ids for *aggregates*, so keep it in mind for M5 heatmaps, where a public grid is fine.

**Static cell representative (no 15-minute re-jitter).** The displayed point is

anchor(owner, q, r) = uniform point in hexagon (q, r), drawn from HMAC(k_loc, `"cell:" <> owner_id <> ":" <> q <> ":" <> r`)

with **no time input**. Map the HMAC bytes to a uniform point in the hexagon, for example by rejection sampling from the bounding rectangle over successive 32-bit words. Its properties:

- **Averaging is useless.** Every report from a cell returns the same anchor, and the anchor is independent of where the pet is inside the cell (G3).
- **Anchors reveal nothing about the secret offset.** Because anchors are uniform over the whole hexagon, which tiles the plane, anchor positions modulo the lattice are uniform whatever the offset. Restricting anchors to a disc around each cell centre would leak the offset after a few cells.
- **Pets of one owner snap identically** (G6).
- **The honest bound is the cell diameter.** The real fix is always within 2·R_hex of the anchor, so `approximate_radius_m` becomes **600** (R_hex = 300 m), which keeps the API contract "always within".
- **The UI must draw a circle, never the hexagon.** Drawing the hexagon would reveal the owner's secret lattice.

**Temporal coarsening, publication delay, and change-only frames.**

- **Coarse time.** Non-lost `community_recorded_at` is floored to the 15-minute bucket in which the pet entered its current published state. The UI shows a freshness tier ("in the last hour", "earlier today") rather than "14 s ago".
- **Delay.** Non-lost changes are published after a delay D, **15 minutes by default**. At an assumed 1.2–1.5 m/s walking pace, a pet travels about 1.1–1.35 km in 15 minutes, so real-time interception from the map is impractical and the absence signal arrives after the fact. **Removals** (the pet re-entering its zone) go through the same delay. Otherwise the removal time would reveal the arrival home in real time.
- **Each change matures on its own clock: a queue, not a single pending slot.** A single per-device pending slot fails on continuous walks. The mean chord of a 300 m hexagon is about 410 m, so a walking pet changes published cell roughly every 5 minutes. If every change overwrote `pending_publish_at = now + 15 min`, the deadline would keep receding, and the pet would appear only 15 minutes after the walk *ends*. Keeping the earliest deadline instead (`LEAST(pending_publish_at, now + 15 min)`) while overwriting the location removes the starvation, but then publishes the newest cell, which can be seconds old. The design therefore queues every non-lost change of the published tuple in a small `community_pending_updates` table (§4.6). Each row matures at the time the server observed the change plus D. The community ticker publishes, for each device, the newest matured row and deletes it together with that device's older rows. The map then shows each pet's state exactly D behind real time: a walk appears 15 minutes after the hysteresis makes the pet visible and then advances cell by cell, and nothing published is younger than D. Marking a pet lost or private deletes its queued rows in the same transaction, so a matured non-lost row can never overwrite a lost pin or republish a private pet.
- **Change-only frames.** A frame is published only when the published tuple (anchor, visible, lost) changes. Uploads that keep the pet in the same cell produce **no frame**, so the frame cadence carries no information about wake cadence (G5).

### 4.5 Layer 4: materialized community projection and anti-scraping hardening

**Materialize the projection, and make it the only thing the read path can see.**

- Store the public projection in dedicated columns on `devices`: `community_location`, `community_recorded_at`, `community_is_lost`, and `community_radius_m`. These are `NULL` when the pet is hidden, private, inside the zone, or not yet published.
- Ingestion and the configuration, sharing, and lost endpoints, plus the delay ticker (§4.6), compute these columns. A GiST index covers `community_location`.
- `db/community.list_visible` selects and filters **only** these columns, with exact (non-widened) `ST_DWithin` or `ST_Intersects` on `community_location`, and returns a new type with no real coordinates (for example `PublishedPet`).
- The `LIMIT` then truncates exactly the set the response shows, and **V1 disappears by construction**. There is no margin and no post-filter left to disagree with.

To reach ROADMAP's **"Enforced by construction"** column (a database constraint rejects the violation), go further. Expose the read path as a view (`community_pets`) and run it through a PostgreSQL role granted `SELECT` only on the view's columns. Any future query that touches `last_location` on that connection then fails at runtime. The cost is a second `pog` pool.

**Privacy by default (opt-in).**

- Change `devices.map_visibility DEFAULT 'community'` to **`'lost_only'`**, and change `device.validate`'s default to `sharing.LostOnly`.
- Turning on `community` goes through an onboarding step that sets the Home Privacy Zone first (fail closed, Layer 1).
- **Sub-decision for P0:** whether existing `community` devices are silently kept, downgraded with a notice, or hidden until a zone exists. The recommendation is to downgrade to `lost_only` with an in-app notice. The project is pre-production, and every existing device was created under the leaky defaults.

**Viewport-scoped WebSockets and rate limits.**

- Replace the global `OtherOwners` fan-out with region-scoped subscriptions. The client sends `{"type": "community_viewport", "bbox": [...]}`, which the socket handler ignores today (`mist.Text(_)`). `pubsub.matches` tests the event's published point against the subscriber's box.
- Cap the box area (for example 25 km × 25 km), the re-subscription rate (for example once per 10 s), and the number of distinct boxes per hour, so one socket cannot sweep the world.
- Apply the same caps to `GET /api/v1/community/pets`. That means dropping or bounding the `Anywhere` query and capping area per request.
- Add per-owner and per-IP rate limits on `GET /api/v1/community/pets` and `POST /api/v1/auth/register` (`429` with `Retry-After`), which is B2's open criterion in [ROADMAP.md](../ROADMAP.md).
- Optionally gate community-map access on account age (for example 24 h) or a verified email to raise the cost of Sybil accounts.

**Household hygiene.**

- Key the grid, the anchors, and the zone by `owner_id`, never `device_id`.
- Replace `owner_display_name` on the community map with an optional, separate **community handle** (a first name or nickname), or omit it. Today `owners.display_name` is the account's name and is often a full real name ([004_owners_sessions_and_community_map.sql](../backend/priv/migrations/004_owners_sessions_and_community_map.sql), line 24).
- Add a freshness cutoff (for example 7 days since `community_recorded_at`), after which a pet leaves the map.

### 4.6 Architecture and schema sketch `[Proposed]`

**Migration sketch.** This is *not implemented* as written. Names and bounds are illustrative, and idempotency guards (`DO` blocks for constraints) are omitted.

**Migration numbering.** The sketch was written as `005`, but `005` and `006` went to polygon safe zones ([#29]) and alert deliveries ([#32]). P0 shipped in [#34] as [`007_community_privacy_hardening.sql`](../backend/priv/migrations/007_community_privacy_hardening.sql): the `lost_only` default, the explicit lost columns, `devices_lost_state`, `devices_private_never_published`, the `community_*` projection (which also stores `community_lat`, `community_lng`, and `community_is_approximate`), and the index swap. The rest of the sketch (`owner_privacy_zones`, the zone-state columns, `devices_coarse_community_time`, and `community_pending_updates`) is P1, migration `008` or later; P2 is `009` or later.

```sql
-- PROPOSED (numbering: see the note above): owner privacy zones, explicit lost state, materialized community projection.

CREATE TABLE IF NOT EXISTS owner_privacy_zones (
    owner_id      UUID PRIMARY KEY REFERENCES owners (id) ON DELETE CASCADE,
    -- Randomly offset centre. The home point the owner entered is used once to
    -- draw the offset and is not stored.
    center        GEOGRAPHY(POINT, 4326) NOT NULL,
    radius_in_m   DOUBLE PRECISION NOT NULL CHECK (radius_in_m BETWEEN 300 AND 3000),
    radius_out_m  DOUBLE PRECISION NOT NULL CHECK (radius_out_m >= radius_in_m + 50),
    grid_ref_lat  DOUBLE PRECISION NOT NULL CHECK (grid_ref_lat BETWEEN -85 AND 85),
    neighborhood  TEXT NOT NULL,                      -- static macro-area id for the roster
    source        TEXT NOT NULL CHECK (source IN ('owner', 'night_cluster')),
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

ALTER TABLE devices
    ALTER COLUMN map_visibility SET DEFAULT 'lost_only',
    ADD COLUMN IF NOT EXISTS is_lost               BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS lost_since            TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS lost_expires_at       TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS in_privacy_zone       BOOLEAN NOT NULL DEFAULT TRUE,  -- fail closed
    ADD COLUMN IF NOT EXISTS outside_streak        SMALLINT NOT NULL DEFAULT 0,
    -- recorded_at of the newest fix the zone state machine evaluated; older or
    -- equal fixes are stale and ignored, like safe_zone_states.updated_at.
    ADD COLUMN IF NOT EXISTS privacy_zone_updated_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS community_location    GEOGRAPHY(POINT, 4326),
    ADD COLUMN IF NOT EXISTS community_recorded_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS community_is_lost     BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS community_radius_m    INTEGER,
    ADD CONSTRAINT devices_lost_state CHECK (
        (is_lost AND lost_since IS NOT NULL AND lost_expires_at > lost_since)
        OR (NOT is_lost AND lost_since IS NULL AND lost_expires_at IS NULL)),
    ADD CONSTRAINT devices_private_never_published CHECK (
        map_visibility <> 'private' OR community_location IS NULL),
    -- Exact 15-minute alignment with no fractional seconds. Not
    -- extract(epoch ...)::bigint % 900: the cast rounds, so 12:00:00.123456
    -- would pass and leak the sub-second time.
    ADD CONSTRAINT devices_coarse_community_time CHECK (
        community_is_lost OR community_recorded_at IS NULL
        OR community_recorded_at = date_bin('15 minutes', community_recorded_at,
                                            TIMESTAMPTZ '1970-01-01 00:00:00+00'));

-- Delayed publication queue: one row per non-lost change of the published
-- tuple. Each row matures on its own clock, so a continuous walk cannot
-- starve publication (§4.4).
CREATE TABLE IF NOT EXISTS community_pending_updates (
    id           BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    device_id    UUID NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    visible      BOOLEAN NOT NULL,
    location     GEOGRAPHY(POINT, 4326),            -- static anchor; NULL for a removal
    recorded_at  TIMESTAMPTZ NOT NULL,              -- coarse (15-minute) time to publish
    publish_at   TIMESTAMPTZ NOT NULL,              -- when the server saw the change, plus D
    CHECK (visible = (location IS NOT NULL))
);

-- 004's index serves the real-location prefilter that V1 abuses.
DROP INDEX IF EXISTS idx_devices_community_location_gist;
CREATE INDEX IF NOT EXISTS idx_devices_published_location_gist
    ON devices USING GIST (community_location) WHERE community_location IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_community_pending_updates_due
    ON community_pending_updates (publish_at, device_id);
```

Note that `004` named its GiST index on `last_location` `idx_devices_community_location_gist`. The proposal drops it and uses a distinct name for the new one, so the two are never confused; `007` does exactly this.

**Ingestion and delayed-publication flow:**

```mermaid
flowchart TD
    A["Collar upload: POST /api/v1/telemetry or /batch"] --> B["ingest.ingest: lock device row, store points, geofences, battery"]
    B --> C["devices.last_* advanced (private, owner only)"]
    C --> D{"map_visibility = private?"}
    D -->|yes| N0["nothing published"]
    D -->|no| E{"is_lost and not expired?"}
    E -->|yes| F{"Home Guard: zone state hidden?"}
    F -->|hidden, no override| H1["hold exact point, list as Lost near neighborhood, notify owner"]
    F -->|visible or override| X["exact point, community_is_lost = true"]
    E -->|no| G{"Hysteresis: within R_in, or fewer than 2 fixes beyond R_out?"}
    G -->|hidden| N2["pending removal from street map (roster only)"]
    G -->|visible| P["owner-keyed hex cell, static anchor, time floored to 15 min"]
    P --> Q{"anchor, visibility or lost state changed?"}
    Q -->|no| Z["no frame"]
    Q -->|yes| R["enqueue a community_pending_updates row, publish_at = now + 15 min"]
    N2 --> R
    R --> T["community ticker: supervised actor, runs every 60 s, promotes each device's newest due row"]
    T --> U["devices.community_* updated"]
    X --> U
    U --> V["CommunityPetUpdated or CommunityPetRemoved, viewport-scoped fan-out"]
    W["GET /api/v1/community/pets"] --> Y["db/community.list_visible reads community_* only, exact filter, then LIMIT"]
```

The **community ticker** is a new supervised OTP actor, a sibling of the PubSub actor. Publication has to happen on the BEAM, because it emits PubSub events, so a TimescaleDB background job would not be enough. The ticker selects due queue rows with `FOR UPDATE SKIP LOCKED`, promotes each device's newest due row to `community_*`, deletes it together with that device's older rows, and publishes after commit, which mirrors the existing "publish after the write commits" rule in [pubsub.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/pubsub.gleam).

**Domain sketch (Gleam).**

```gleam
// PROPOSED: not on the tree.
pub type ZoneState {
  Hidden(outside_streak: Int)
  Visible
}

pub type ZoneDecision {
  /// Store the state and set privacy_zone_updated_at to the fix's recorded_at.
  Advance(state: ZoneState)
  /// recorded_at <= privacy_zone_updated_at (a late batch): keep the state
  /// and outside_streak unchanged, like geofence.IgnoreStale.
  IgnoreStale
}

/// Fail closed: poor accuracy or any fix within R_in hides; two consecutive
/// fixes beyond R_out are needed to show. Stale fixes are ignored.
pub fn next_zone_state(state: ZoneState, updated_at: Option(Timestamp),
                       recorded_at: Timestamp, distance_m: Float,
                       accuracy_m: Float, zone: PrivacyZone) -> ZoneDecision

/// The only coordinates the community read path ever sees.
pub type PublishedPet {
  PublishedPet(pet_id: Uuid, name: String, handle: Option(String), is_lost: Bool,
               latitude: Float, longitude: Float,
               approximate_radius_m: Option(Int), recorded_at: Timestamp)
}
```

**UI impact on [community.js](../backend/priv/static/community.js):**

- **Halo.** `DEFAULT_RADIUS_M` and the halo follow `approximate_radius_m` (600 m at R_hex = 300 m). The halo stays a dashed circle. Never draw the hexagon.
- **Freshness.** Replace "Updated 14 s ago" with freshness tiers for non-lost pets.
- **Neighborhood panel.** Add a roster next to the existing community list: names, photos, and "seen at <park> this week", with no live state.
- **Separate Lost control.** Lost becomes its own control, separate from the cadence buttons in `app.js`, with a confirmation dialog. It opens the **Home Guard** modal when the pet is inside the zone, and shows a "Lost mode paused" banner on auto-pause.
- **Onboarding.** Turning on `community` opens a zone editor. It can reuse the safe-zone circle editor (`zone-editor.js`) with radius presets for urban, suburban, and rural areas.

### 4.7 Residual risk after all four layers

These risks remain and should be stated, not hidden:

- **Zone reconstruction.** Over many walks, the first and last visible anchors outline the zone. In the worst case the attacker learns the zone exactly and the home is in the 0.950 R² disc (§4.2 table). Per-walk randomized trimming would blur the outline, but Dhondt et al. show that boundary noise averages out. Truncation, which the zone already is, is the robust part.
- **Lost near home.** The Home Guard trades search effectiveness near home for privacy. The override exists because the trade is sometimes wrong.
- **Cross-account households.** Two people in one household with separate accounts get independent grids and zones. Their intersection narrows the home. Mitigations are a "household" link between accounts, or simply larger radii.
- **Physical observation.** A neighbor who sees Luna enter a door learns the address. No software fixes that.
- **Key rotation.** Rotating `SECRET_KEY_BASE` re-draws every anchor and offset, the equivalent of regenerating every zone and grid. It should be rare and deliberate. In development, a missing key is already replaced by a random one at every start ([backend/README.md](../backend/README.md)).

## 5. Phased rollout and adversarial verification plan

### 5.1 Phases

| Phase | Status | Items | Main code touchpoints | Closes |
| --- | --- | --- | --- | --- |
| **P0: immediate hardening (critical leaks first)** | `Done (#34)` | **(1)** Materialize `community_location` / `community_recorded_at`, still using today's 150 m cell, and make `list_visible` read only them. This kills the `LIMIT` oracle. **(2)** Decouple `is_lost` from `tracking_mode = live`: explicit state, confirmation, TTL. **(3)** Default `map_visibility` to `lost_only`, plus the existing-device sub-decision. **(4)** Remove the 15-minute jitter rotation: a static anchor per (owner, cell), keyed by `owner_id`. **(5)** No frame when the published state is unchanged. | `db/community.gleam`, `handlers/community.gleam`, `domain/community.gleam`, `ingest.gleam`, `handlers/telemetry.gleam`, `handlers/devices.gleam`, `domain/device.gleam`, migration [`007`](../backend/priv/migrations/007_community_privacy_hardening.sql) (planned as `005`), `app.js` | V1, V5, V4, V6 (default and cadence) |
| **P1: core home protection** | `Planned` | Owner-scoped asymmetric Home Privacy Zones with hysteresis; Home Guard; owner-keyed offset hex grid (R_hex = 300 m) outside home; 15-minute temporal coarsening and 15-minute publication delay (community ticker actor) | New `domain/privacy_zone.gleam` and `domain/hex_grid.gleam`, `owner_privacy_zones`, ticker actor in the supervision tree, `community.js`, zone onboarding, migration `008` or later | V2, V3, V6 (absence) |
| **P2: community belonging and anti-scraping** | `Planned` | Neighborhood roster for pets at home; automatic nighttime home-cluster prompt; viewport-scoped WebSockets and rate limits (B2); optional park and POI snapping; optional k ≥ 5 heatmaps; community handle instead of `owner_display_name` (shipped early, in P0: `owners.community_handle`, [#34]); freshness cutoff | Migration `009` or later, `pubsub.gleam` (geo filter), `ws.gleam` (inbound viewport message), rate-limit middleware in `web.gleam`, OSM POI and neighborhood data, `community.js` | V6 (fan-out, linkage), G7 |

P0 is deliberately small. Items (1), (2), and (4) change no visible UI except the Lost confirmation. Item (3) changes only a default.

### 5.2 Adversarial verification matrix

This matches the rigor of `internet-of-dogs`'s V3 and V4: each property gets a check that fails when the property breaks, and each check is proven to fail by a mutant. Since [#34], T1 and the P0 parts of T2, T4, T5, T6, and T7 run in CI: `community_test` in `backend-unit`, and `privacy_probe.py --verify` (T1, T5, T6, T7) in `backend-e2e`. The P1 and P2 parts, T3, T8, and the T9 mutants are still **proposed**.

| ID | Test | Asserts | Kind and CI job | Phase |
| --- | --- | --- | --- | --- |
| T1 | **SQL `LIMIT` oracle regression** | Against the real database: create a victim V, a Sybil dummy D older than V, and an attacker A. (a) **Noninterference:** move V's real `last_location` between two points with identical published projection. A fixed suite of probes (circles, boxes, `limit` from 1 to 500, `lost_only`) returns byte-identical responses. (b) **End-to-end:** run the full binary search from §2.3 and assert that the recovered estimate is no closer to the real fix than the published anchor's bound. | E2E script (for example `backend/scripts/privacy_probe.py --verify`) in CI `backend-e2e` | P0 |
| T2 | **Averaging convergence** | 100 or more fixes spread across at least 100 15-minute buckets and random positions inside one cell yield exactly **one** distinct published point. Moving the fix inside the cell does not change it. | `gleeunit` property test, CI `backend-unit` | P0 (cell), P1 (hex) |
| T3 | **Boundary ping-pong hysteresis** | Simulated fixes alternating at R_in ± 15 m and at R_out ± 15 m, with poor-accuracy fixes mixed in, cause **at most one** visibility transition and never a hidden-to-visible transition without 2 consecutive fixes beyond R_out. A late batch of walk fixes recorded at or before `privacy_zone_updated_at` changes neither the state nor `outside_streak`. | `gleeunit` property test | P1 |
| T4 | **Multi-pet household** | Two devices of one owner in the same cell produce identical anchors and the same zone suppression. Devices of two different owners in the same cell produce independent anchors. | `gleeunit` and DB test | P0 (anchor), P1 (zone) |
| T5 | **Lost-at-home guard** | Activating `is_lost` while the zone state is hidden emits **no** frame or REST row with exact coordinates (captured through a `pubsub_test` subscriber). Re-entering R_in while lost removes the exact pin and sets the auto-pause notice. Toggling `tracking_mode = live` alone changes nothing that others see. | `pubsub_test` + `simulate_community.py --verify` scenario | P0 (decoupling), P1 (guard) |
| T6 | **Default visibility** | A device created without `map_visibility` is `lost_only`. The schema default is checked in CI `backend-e2e`, like the existing `004` column checks. | Unit + E2E | P0 |
| T7 | **Temporal coarsening and delay** | A non-lost `community_recorded_at` is aligned to a 15-minute boundary with no fractional seconds (also enforced by the `date_bin` CHECK constraint). No frame is emitted before its queue row's `publish_at`. Removals are delayed too. A continuous walk that changes cell every 5 minutes shows each cell 15 minutes after the pet entered it, not 15 minutes after the walk ends. Uploads without a state change emit zero frames. | Unit + E2E | P0 (frames), P1 (delay) |
| T8 | **Viewport scoping and rate limits** | A subscriber whose viewport excludes the pet receives no frame. Oversized viewports and fast re-subscriptions are rejected. Bursts get `429` with `Retry-After`. | `ws_test`, `router_test`, E2E | P2 |
| T9 | **Fail-closed V3 mutants** | Each mutant must make at least one of T1–T8 fail: **(m1)** `db/community.gleam` reverted to filter on `last_location` with a margin; **(m2)** `Live` re-coupled to exact projection; **(m3)** hysteresis removed (hide and show both at R_in); **(m4)** the anchor HMAC re-includes a time bucket; **(m5)** the grid keyed by `device_id`; **(m6)** the publication delay set to 0; **(m7)** the `map_visibility` default reverted to `community`; **(m8)** the Home Guard check removed | Added to the mutant list of ROADMAP V3 (`scripts/bug_injection_test.sh`, CI `bug-injection`, both planned) | P0–P2 |

## 6. Out-of-scope threats and future defense layers

This design does **not** protect against:

- **A compromised backend, database, or stolen backups.** `telemetry` and `devices.last_*` hold every raw fix. Anyone with database access has every home.
- **A malicious server operator or insider.** The server computes the projection, so it necessarily sees the input.
- **Physical compromise of a collar**, or **RF or BLE sniffing** near the pet.

If the threat model expands, these are the next layers, each a separate project:

- **Retention (ROADMAP B4).** TimescaleDB retention and compression policies on `telemetry` limit how much history a breach exposes. A separate, shorter retention for fixes inside the home zone is possible, because geofencing needs only recent state.
- **Do not persist raw indoor telemetry, and offload home detection to firmware.** The rev 1 collar plans passive Wi-Fi BSSID or BLE beacon home detection to skip GNSS and cellular at home ([power-budget.md](power-budget.md#25-home-offload-rev-1); [firmware-architecture.md](firmware-architecture.md)). That is also a privacy win: a collar that recognizes home and reports "at home" instead of coordinates never sends the home fix to the server at all. The power-budget model estimates 40 Wi-Fi scans a day at 0.22 mAh/day instead of 40 full GNSS and cellular wakes. The planned firmware has no such report type yet, and the protocol ([protocol/README.md](../protocol/README.md)) would need one.
- **End-to-end encryption (in the style of Apple Find My).** Encrypting fixes to the owner's keys would remove the server from the trust base. It conflicts directly with everything the server does with plaintext coordinates: PostGIS geofencing in `ingest` (safe-zone exits and alerts), the community projection, and Lost-mode fan-out. E2EE becomes viable only if geofences move on-device (collar or phone), and if the community map is built from *client-computed* coarse projections. Those would be signed but not verifiable by the server, which reopens the question of trusting clients. It is a different architecture, not a feature.

## 7. Open product and engineering decisions

**Confirmed decisions for P1 and P2.** The team has confirmed:

1. **Home state on the community map (row 1): (a).** Inside the Home Privacy Zone the street-map pin is fully suppressed, and the pet appears only on a static **Neighborhood Roster**: no live occupancy, no wake timestamps, and owners merged until `k >= 5` (§4.2). P2.
2. **Lost mode Home Guard (§4.3).** Exact location is held inside the Home Privacy Zone, with an **explicit per-incident override** after a warning, and exact broadcast is **paused automatically** if the pet re-enters R_in. P1.
3. **Owner identity on the community map (row 4): optional community handle**, pet name only by default. Already shipped in P0 as `owners.community_handle` ([#34]).
4. **Rollout: three PRs.** P0 `Done (#34)`, P1 `Planned`, P2 `Planned` (§5.1).

Rows 2, 3, and 5, and the other decisions listed under the table, are not separately confirmed; the P1 plan in [ROADMAP.md](../ROADMAP.md) B5 uses their recommended defaults.

| # | Decision | Options | Trade-offs | Recommended default |
| --- | --- | --- | --- | --- |
| 1 | Home state on the community map | (a) Full pin suppression + ambient neighborhood roster; (b) a macro-cell anchor pin at the neighborhood level | (a) Strongest privacy, but needs roster UI and neighborhood data. (b) Keeps pets "on the map", but a nightly anchor is a coarse home marker, and a roster without live state conveys belonging just as well. | **(a)** suppression + roster, with no live home state |
| 2 | Default Privacy Zone radius by density | Urban 400 m; suburban 600–800 m; rural 1,500 m (owner-adjustable, minimum 300 m) | Larger radii protect better (§4.2) but hide more walks and widen the Lost-near-home gap. Density can be inferred from OSM building counts or chosen by the owner. | **400 / 700 / 1,500 m** presets chosen by the owner at onboarding, with a density-based suggestion |
| 3 | Non-lost walk publication delay | 0 min; 15 min; 30 min; "after the walk ends" | 0 min gives a live absence signal. 15 min puts the pet about 1.1–1.35 km away at walking pace. 30 min or after the walk is stronger but less social. | **15 min**, owner-selectable up to "after the walk" |
| 4 | Owner identity on the community map | Full `owner_display_name`; pet-only; optional community handle (first name or nickname) | The full name enables doxxing and household linkage. Pet-only maximizes privacy but weakens "who are my neighbors". A handle is the owner's choice. | **Optional community handle**, pet-only by default |
| 5 | Outside-home spatial grid | Pure-Gleam owner-keyed offset hexagons; PostGIS with `h3-pg`; an H3 NIF | Pure Gleam: secret per-owner edges, no native dependency, about 100 lines. H3: standard ids and a public grid, but a C extension or NIF and public edges. | **Pure-Gleam owner-keyed hexagons** for per-pet projection; H3 only for future aggregates (M5) |

Other decisions raised in this document: R_hex = 300 m or 400 m (§4.4); the treatment of existing `community` devices in P0 (§4.5; resolved in [#34]: `007` downgrades them to `lost_only`); the lost-pet visibility radius (25 km) and TTL (24 h) (§4.3; [#34] shipped the TTL, 24 h by default); and whether community access requires account age or a verified email (§4.5).

## 8. References

- Karel Dhondt, Victor Le Pochat, Alexios Voulimeneas, Wouter Joosen, and Stijn Volckaert. *A Run a Day Won't Keep the Hacker Away: Inference Attacks on Endpoint Privacy Zones in Fitness Tracking Social Networks.* ACM CCS 2022, pp. 801–814. <https://doi.org/10.1145/3548606.3560616> (extended version with appendices: <https://lepoch.at/files/epz-inference-attacks-ccs22.pdf>).
- Wajih Ul Hassan, Saad Hussain, and Adam Bates. *Analysis of Privacy Protections in Fitness Tracking Social Networks -or- You can run, but can you hide?* 27th USENIX Security Symposium, 2018, pp. 497–512. Cited here through Dhondt et al.'s summary; the paper itself was not re-read for this document.
- Miguel E. Andrés, Nicolás E. Bordenabe, Konstantinos Chatzikokolakis, and Catuscia Palamidessi. *Geo-Indistinguishability: Differential Privacy for Location-Based Systems.* ACM CCS 2013, pp. 901–914. <https://doi.org/10.1145/2508859.2516735> (arXiv:1212.1984).
- Nicolás E. Bordenabe, Konstantinos Chatzikokolakis, and Catuscia Palamidessi. *Optimal Geo-Indistinguishable Mechanisms for Location Privacy.* ACM CCS 2014, pp. 251–262. <https://doi.org/10.1145/2660267.2660345> (arXiv:1402.5029).
- iNaturalist Help. *What is geoprivacy? What does it mean for an observation to be obscured?* <https://help.inaturalist.org/support/solutions/articles/151000169938>
- H3 documentation. *Tables of Cell Statistics Across Resolutions.* <https://h3geo.org/docs/core-library/restable/>, and the H3 overview, <https://h3geo.org/docs/>
- Internal cross-references:
  - [ROADMAP.md](../ROADMAP.md): the trust model and the V3, B2, and B4 items.
  - [backend/README.md](../backend/README.md).
  - [research/backend-and-database.md](backend-and-database.md).
  - [research/power-budget.md](power-budget.md).
  - [research/firmware-architecture.md](firmware-architecture.md).
  - The audited code: [migration 004](../backend/priv/migrations/004_owners_sessions_and_community_map.sql), [domain/community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/community.gleam), [domain/sharing.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/sharing.gleam), [domain/safe_zone.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/safe_zone.gleam), [domain/query_params.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/domain/query_params.gleam), [db/community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/db/community.gleam), [handlers/community.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/community.gleam), [handlers/devices.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/devices.gleam), [handlers/telemetry.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/telemetry.gleam), [handlers/auth.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/handlers/auth.gleam), [pubsub.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/pubsub.gleam), [ws.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/src/pet_tracker/ws.gleam), [community.js](../backend/priv/static/community.js), [community_test.gleam](https://github.com/lambdaclass/internet-of-dogs/blob/6edd88afd686e787c521a699c67bb127b1247968/backend/test/pet_tracker/domain/community_test.gleam).

[#20]: https://github.com/lambdaclass/internet-of-dogs/pull/20
[#21]: https://github.com/lambdaclass/internet-of-dogs/pull/21
[#29]: https://github.com/lambdaclass/internet-of-dogs/pull/29
[#32]: https://github.com/lambdaclass/internet-of-dogs/pull/32
[#34]: https://github.com/lambdaclass/internet-of-dogs/pull/34
