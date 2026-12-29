# Commercial Tracker Comparison

How the `internet-of-dogs` collar compares with commercial pet trackers on hardware, cost, and lock-in, what those products teach the design, and the experiment that will settle the comparison with measurements.

> **Provenance (read first):**
>
> - **Commercial figures are vendor-claimed.** They come from product listings, plan pages, and support articles checked in December 2026 (see [Sources](#sources)). Prices are US retail estimates before tax and change often with promotions and bundles. Battery claims reflect each vendor's own test conditions. None of them were measured by this project.
> - **The Whistle shutdown is a documented market event,** not a vendor claim: the Whistle platform went offline on August 31, 2025, and Whistle trackers stopped working.
> - **`internet-of-dogs` has zero physical hardware and zero field measurements.** Dev-kit figures are vendor datasheet or listing values. Rev 1 figures are targets and first-order estimates from [hardware-research.md](hardware-research.md); that board has not been designed, built, or measured. The firmware's on-target flow has not been tested on hardware yet ([firmware/README.md](../firmware/README.md)). Measured results are published in [docs/BENCHMARKS.md](../docs/BENCHMARKS.md), which has no comparison with a commercial tracker yet, and this document will be updated to match them.

## 1. Comparison matrix

The **Basis** column states where each row's figures come from. Weights for commercial products include battery and enclosure; the dev-kit weight does not.

| Product | Basis | Category | Connectivity | Weight / size | Water rating | Battery (claimed / target) | Upfront (USD) | Recurring (USD) | Openness / lock-in |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **Tractive GPS Dog 6** (Standard / XL) | Vendor claim, Dec 2026 | Global cellular GPS + health tracker; subscription required | LTE Cat-M1 with 2G fallback; built-in multi-network SIM (175+ countries on Premium); Wi-Fi Power Saving Zones | ~39 g; ~71 x 28 x 18 mm; dogs >= 4 kg | IP68 | ~1 week normal use; up to 2 weeks with Wi-Fi zones; XL up to 6 weeks; Live Mode updates every 2-3 s | ~$79 (XL ~$89) | Mandatory plan, ~$5-10/mo effective depending on tier and term (section 2) | Closed hardware, firmware, cloud, and SIM |
| **Fi Series 3+** | Vendor claim, Dec 2026 | Collar-integrated US cellular GPS + behavior tracker; membership required | AT&T LTE-M (US only); GPS/GLONASS/Galileo; Wi-Fi, BLE, and Fi Base offload | ~47 g unit; ~81.5 x 30 x 11.5 mm; stainless frame (400 lb pull rating) | IP68 / IP66K (1.5 m, incl. saltwater) | Up to 3 months on Base / Wi-Fi; 2-6 weeks at moderate-to-high use; ~2 days in Lost Dog Mode | ~$99-129 | Mandatory membership, ~$14-19/mo (~$189/yr, ~$339/2 yr) | Closed hardware, firmware, cloud; US-only carrier |
| **PitPat GPS** | Vendor claim, Dec 2026 | Cellular GPS with **no subscription** (data included in hardware price) | LTE-M / NB-IoT with factory-installed lifetime SIM; GPS; motion sensors | ~30 g; ~60 x 34 x 18 mm | IP67 | Several days to ~1 week, assuming on-demand locating and walk tracking rather than continuous geofence polling | ~$159 (GBP 149); some US listings up to ~$230 | $0 | Closed hardware, firmware, cloud; embedded non-replaceable SIM; works only while vendor servers stay online |
| **Whistle Switch** | Historical; **service ended 2025-08-31** | Cellular GPS with swappable dual battery packs | AT&T cellular; 15 s tracking | Small dogs and cats (>= 5 lb) | IPX8 | Up to 20 days (historical claim) | ~$67-80 | ~$8-10/mo | Closed; platform shut down after the Tractive acquisition, all units non-functional |
| **Garmin Alpha T 20** | Vendor claim, Dec 2026 | Off-grid VHF + GPS collar for hunting and working dogs | Dedicated VHF to a Garmin Alpha handheld, up to 9 mi (14.5 km) line of sight; GPS; Wi-Fi for software updates only | ~168.5 g with strap; dogs >= 25-30 lb | 1 ATM (10 m) | 25 h at 2.5 s / up to 68 h dynamic (standard pack); 50 h / 136 h (extended pack) | ~$250 collar + $400-800+ handheld | $0 | Closed RF protocol and ecosystem; no cloud dependency for tracking |
| **Apple AirTag** | Vendor claim, Dec 2026 | Crowdsourced BLE / UWB item finder; **not a GPS tracker** | BLE + UWB + NFC + speaker via Apple Find My; no GPS, no cellular | 11 g; 31.9 mm dia. x 8.0 mm | IP67 | > 1 year (CR2032 coin cell) | ~$29 (collar holder extra) | $0 | Closed; iOS-only; depends on nearby Apple devices |
| **`internet-of-dogs` dev kit** (LILYGO T-SIM7080G-S3) | Dev-kit datasheet; **unmeasured** | Bench / firmware prototype, **not a wearable collar** | SIM7080G LTE-M / NB-IoT + GNSS (GPS/GLONASS/BeiDou/Galileo, RF front end time-shared with LTE); ESP32-S3 Wi-Fi 4 / BLE 5.0 (not used by the firmware yet); AXP2101 PMU | ~66 g bare board without 18650 cell, antennas, or enclosure; ~110 x 32 x 19.5 mm | None (no enclosure) | Unmeasured | ~$30 board + antennas + cell | User-chosen IoT SIM | MIT firmware and backend; off-the-shelf vendor board |
| **`internet-of-dogs` rev 1** (custom PCB) | **Target only: not designed, built, or measured** | Open cellular GPS collar; no vendor subscription | LTE-M (`nRF9151`) or LTE Cat-1 bis, decided by dev-kit coverage measurements; low-power L1 GNSS; BLE / Wi-Fi home offload; accelerometer | 25-45 g complete with 500-800 mAh LiPo and enclosure | IP67 target | ~1-3 weeks Normal mode, ~1-2 days Live mode (datasheet estimates) | ~$40-70 small-batch BOM (estimate, not quoted) | User-chosen carrier SIM, assumed ~$1-3/mo; $0 vendor software | MIT open hardware (planned), firmware, backend, and web app |

Notes:

- **Battery figures are not comparable across rows.** Each vendor measures under its own cadence, home-offload conditions, and battery size, and the `internet-of-dogs` figures are estimates. Section 5 defines the normalized measurement that replaces this column.
- **The dev kit is a firmware bench, not a collar.** It is heavier than every commercial product except the Garmin collar before adding a cell (a typical 18650 cell alone weighs ~45-50 g). It must not be worn by a small or medium pet.
- **Rev 1 openness is planned, not published.** The KiCad project, BOM, and enclosure files do not exist yet. The root [README.md](../README.md) states the MIT license for the whole project; firmware and backend source are public today. Hardware details: [hardware-research.md](hardware-research.md). Firmware status: [firmware/README.md](../firmware/README.md). Backend: [backend/README.md](../backend/README.md).

## 2. Three-year total cost of ownership

### Assumptions

- One pet, 36 months, USD, list prices as of December 2026, before tax, shipping, and promotions. Promotions often lower commercial hardware prices.
- Subscriptions use the cheapest combination of vendor terms that covers exactly 36 months. If a cheaper prepaid term runs past 36 months, it is shown separately, amortized over 36 months, with the cash outlay noted.
- Tractive plan prices are from the vendor's US plan page: Basic $108/yr (1-yr term) or $144 per 2 years; Premium $120/yr, $168 per 2 years, or $300 per 5 years. Basic limits history to 24 h and to a single country; Premium adds global coverage and 365-day history.
- The owner already has a smartphone (AirTag requires an iPhone). Owner time, loss and damage replacement, and accessories are excluded for every row.
- **`internet-of-dogs` rows assume a rev 1 collar that does not exist.** The BOM estimate is assumed to cover PCB, components, battery, and enclosure. It excludes small-batch setup costs, assembly labor (DIY or paid), certification, shipping, and a charger.
- **Comparing BOM cost to a retail price flatters `internet-of-dogs`.** Retail prices also pay for support, warranty, certification, app development, carrier agreements, and margin.
- **The ~$1-3/mo SIM figure is an unverified assumption.** Data volume per month has not been measured. A stored fix is only 19-34 B ([firmware/README.md](../firmware/README.md)), but the planned HTTPS uplink adds per-wake connection and TLS overhead that may dominate. Measured MB/month from the M3 and H1 milestones in `ROADMAP.md` must replace this assumption.
- Backend hosting: the project-hosted backend or a server the owner already runs adds $0. A dedicated cloud VM for a single collar is shown as a separate row at an assumed ~$5/mo (an assumption, not a quote). One backend instance can serve many collars, so this cost drops per collar as collars are added.

### Totals

| Option | Upfront | Recurring over 36 months | 3-year total | Notes |
| --- | --- | --- | --- | --- |
| Tractive GPS Dog 6, Basic (2-yr + 1-yr terms) | $79 | $144 + $108 = $252 | **$331** | 24 h history, single country |
| Tractive GPS Dog 6, Premium (2-yr + 1-yr terms) | $79 | $168 + $120 = $288 | **$367** | Global coverage, 365-day history |
| Tractive GPS Dog 6, Premium (5-yr term, amortized) | $79 | 36 x $5 = $180 | **$259** | Cash outlay $379; 24 prepaid months remain after year 3 |
| Fi Series 3+ (2-yr + 1-yr membership) | $99-129 | $339 + $189 = $528 | **$627-657** | US only |
| PitPat GPS | $159-230 | $0 | **$159-230** | Data included; depends on vendor servers |
| Whistle Switch | ~$67-80 | ~$8-10/mo until 2025-08-31 | n/a | Service ended; hardware has no residual function |
| Garmin Alpha T 20 + Alpha handheld | $250 + $400-800 | $0 | **$650-1,050** | Off-grid niche; one handheld can serve several collars |
| Apple AirTag | $29 | ~2 replacement CR2032 cells (a few dollars) | **~$30-35** | Not a GPS tracker; requires an iPhone |
| `internet-of-dogs` rev 1 + carrier SIM (project-hosted or existing home server) | $40-70 (target BOM) | 36 x $1-3 = $36-108 | **$76-178** (target) | Unbuilt; SIM cost unmeasured |
| `internet-of-dogs` rev 1 + carrier SIM + dedicated cloud VM (one collar) | $40-70 (target BOM) | $36-108 + 36 x $5 = $216-288 | **$256-358** (target) | VM cost falls per collar with more collars |

### What the numbers say

- **AirTag and PitPat beat `internet-of-dogs` on upfront cost and convenience.** Both can be bought today and work out of the box. AirTag is the cheapest option over any horizon, but it is not a GPS tracker (section 3.4).
- **Against PitPat, the `internet-of-dogs` cost advantage is marginal.** $76-178 versus $159-230 is within the error of an unquoted BOM and an unmeasured data plan. The real difference is openness (replaceable SIM, self-hostable backend), not price.
- **Against subscription trackers, the gap grows with time.** Each extra year adds ~$60-120 for Tractive, ~$189 for Fi, ~$12-36 for a `internet-of-dogs` SIM, and $0 for PitPat, Garmin, and AirTag. Over 36 months, the `internet-of-dogs` target ($76-178) is below Tractive ($259-367) and well below Fi ($627-657), and it carries no vendor lock-in.
- **Hosting can erase the saving.** A dedicated cloud VM for one collar brings `internet-of-dogs` to $256-358, about the same as Tractive. The structural cost advantage needs the project-hosted backend, an existing home server, or several collars sharing one backend.
- **Garmin is a different category.** It is priced for off-grid working dogs and is not a cost competitor for urban companion pets.

## 3. Architectural takeaways (what commercial trackers teach us)

### 3.1 Multi-week battery comes from keeping GNSS and cellular off

The vendors' own claims show where battery life comes from:

- Tractive: ~1 week normally, up to 2 weeks with Wi-Fi Power Saving Zones.
- Fi: up to 3 months on Base or Wi-Fi, 2-6 weeks at moderate-to-high use, ~2 days in Lost Dog Mode.

In both cases, recognizing home multiplies battery life, and Live or Lost modes cut it to days. This is the two-mode strategy in [hardware-research.md](hardware-research.md) (section 4).

For `internet-of-dogs`, these claims mean the 1-3 week Normal-mode target depends on hardware and firmware that do not exist yet:

- **Stationary detection uses GNSS today.** The firmware treats a fix within 25 m of the anchor as stationary ([firmware/README.md](../firmware/README.md), "Collar logic"), so every stationary wake still powers the GNSS receiver.
- **The dev kit cannot skip GNSS at home.** It has no accelerometer, and the firmware does not use the ESP32-S3's Wi-Fi or BLE radios.

Three pieces therefore carry the battery target rather than being optional extras: the rev 1 accelerometer and Wi-Fi/BLE home offload (milestone H2 in `ROADMAP.md`), and deep sleep (milestone M4). The commercial claims show what the battery curve should look like. Only the M4 measurements can show whether `internet-of-dogs` achieves it.

### 3.2 PitPat proves no-subscription cellular is viable

PitPat includes lifetime cellular data in a one-time hardware price. "No subscription" therefore does not set `internet-of-dogs` apart, and this project must not claim it does.

Two caveats apply:

- **PitPat's claims rest on a lighter usage model.** Its battery and data figures assume on-demand locating and walk tracking, not continuous geofence polling, which keeps both battery drain and data volume low. This is a usage-model trade-off, not a free lunch.
- **PitPat still locks the owner in.** The SIM is embedded and cannot be replaced, and the cloud is closed. If the vendor's servers or carrier agreement end, the "lifetime" ends with them, which is the same failure mode as Whistle (section 3.3).

The `internet-of-dogs` difference is structural: the owner chooses and can replace the SIM, and can run the backend themselves ([backend/README.md](../backend/README.md) runs it with Docker Compose).

### 3.3 Whistle: closed-server obsolescence is a real failure mode

Tractive acquired Whistle and shut down the Whistle platform on **August 31, 2025**. Every Whistle tracker stopped working. The hardware was intact but useless without the vendor's servers. Tractive offered Whistle customers a free Tractive tracker and transferred their remaining subscription time, so a migration path existed, but only into another closed system.

The lesson: a closed tracker lasts only as long as the shortest of three lifetimes: the hardware, the vendor's servers, and the carrier or SIM agreement.

`internet-of-dogs` reduces two of these risks:

- **Servers:** the firmware and backend are open, anyone can host the backend, and the device-to-backend protocol is a documented HTTP/JSON API (`POST /api/v1/telemetry`).
- **Carrier or SIM agreement:** the owner chooses the SIM and can switch carriers.

It does not remove them all. Openness does not protect against carrier network sunsets such as 2G shutdowns or LTE-M withdrawal. The project-hosted backend could shut down too, and self-hosting, the escape hatch, takes owner effort.

### 3.4 AirTag is a non-GPS baseline

AirTag beats every other product on cost ($29), weight (11 g), and battery life (> 1 year). It has no GPS and no cellular radio, so it reports a location only when an Apple device passes nearby. For a lost pet, that brings serious limits:

- Updates can be 20-30+ minutes stale.
- It sends no live geofence or escape alerts.
- It works only with iOS.
- A chewed coin cell is an ingestion hazard.
- Coverage collapses in rural areas, in large parks, and in regions with a low iPhone share, which includes much of Latin America.

It is a reasonable $29 secondary backup tag. It is not adequate for escape alerting or for rural or LATAM recovery.

The `internet-of-dogs` collar cannot use this kind of network as a data source. Apple Find My and Google Find Hub are end-to-end encrypted, and we found no documented API that gives their positions to a third-party backend or app. A separate certified BLE chip could still act as a backup on a future PCB revision. See [hybrid-positioning.md §2.3](hybrid-positioning.md#23-can-the-collar-join-apple-find-my-or-google-find-hub).

### 3.5 Garmin VHF buys off-grid range with weight, price, and lock-in

The Alpha T 20 works where no cellular network exists. It offers up to 9 mi (14.5 km) line-of-sight range, 2.5 s updates, and no subscription. The costs:

- **Weight:** 168.5 g, roughly 4-7x the 25-45 g `internet-of-dogs` target; Garmin recommends it for dogs of at least 25-30 lb.
- **Price:** $650-1,050 with the required handheld.
- **Range limits:** range depends on line of sight, and the owner must carry the handheld.
- **Lock-in:** the radio protocol is proprietary and closed.

The open analogue for this niche is the LoRa row in [hardware-research.md](hardware-research.md) (section 2). It is outside rev 1 scope.

## 4. Honest gap analysis

### Where commercial trackers win today

- **They exist.** They ship with certification, warranty, and support. `internet-of-dogs` has no collar hardware, and its on-target firmware flow has not been tested on hardware.
- **Miniaturization:** AirTag 11 g, PitPat ~30 g, Tractive ~39 g, all with enclosure and battery. The `internet-of-dogs` dev kit is ~66 g bare, and the 25-45 g rev 1 figure is a target.
- **Ingress protection:** molded IP67/IP68 enclosures; Fi also claims IP66K and saltwater immersion. `internet-of-dogs` has no enclosure.
- **Turnkey connectivity:** embedded multi-network SIMs with global roaming (Tractive Premium: 175+ countries), carrier certification, and no SIM shopping for the owner. A `internet-of-dogs` owner must source and provision an IoT SIM, and LTE-M roaming in Latin America is unverified ([hardware-research.md](hardware-research.md), section 2).
- **Battery engineering:** home-zone offload (Tractive Wi-Fi zones, Fi Base), tuned duty cycles, and shipping products behind the claims. `internet-of-dogs` has estimates only, with no deep sleep, accelerometer, or Wi-Fi/BLE offload in the firmware yet.
- **Consumer features:** polished mobile apps, push notifications, activity, health, and behavior analytics, built-in LED and buzzer, 2-3 s Live Mode, and UWB last-meter finding (AirTag). `internet-of-dogs` has a browser map served by the backend, circular safe zones, and alerts over its JSON and WebSocket API. It has no native app and no push notifications.
- **Accounts and security:** commercial clouds have user accounts. The `internet-of-dogs` backend on `main` has no owner authentication yet ([backend/README.md](../backend/README.md)).
- **Sealed charging:** Fi charges magnetically on its Base and PitPat on a wireless pad. For `internet-of-dogs`, sealed charging is a design note for rev 1 ([hardware-research.md](hardware-research.md), section 5).
- **Off-grid range:** Garmin VHF works with no network at all. `internet-of-dogs` rev 1 depends on cellular coverage.

### Where `internet-of-dogs` wins structurally (if rev 1 meets its targets)

- **No vendor kill switch:** the firmware and backend are open, so a project shutdown would not brick collars the way Whistle's did, as long as someone runs a backend.
- **No mandatory vendor subscription and a replaceable SIM.** The only recurring cost is a carrier plan the owner picks and can change. Tractive and Fi build in their own SIM; PitPat's embedded SIM cannot be replaced.
- **Data ownership:** location history lives in a database the owner can run, with versioned SQL migrations and an open HTTP/JSON protocol ([backend/README.md](../backend/README.md)).
- **Radio chosen per region:** the LTE-M versus LTE Cat-1 bis decision will rest on measured coverage in the target region, including Latin America. Fi works only on US LTE-M.
- **Repairable and auditable:** schematics, BOM, and enclosure CAD are planned as open files, and the firmware's robustness lints and power-loss fault-injection tests are public ([firmware/README.md](../firmware/README.md)). Commercial units are sealed, and their firmware cannot be inspected. Auditability is not the same as better firmware; it only makes quality checkable.
- **Lower long-run cost than subscription trackers** under the assumptions in section 2, including the hosting caveat.

These are structural properties of the design, not demonstrated outcomes. None of them matters if the collar fails to find the pet.

## 5. Decisive head-to-head experiment protocol

This protocol turns section 1 from vendor claims and estimates into measurements. It implements the commercial comparison required by milestones H1 (dev-kit bench validation) and H3 (field trials) in `ROADMAP.md`. Results go to `docs/BENCHMARKS.md`.

### 5.1 Setup

- **Trackers on one collar:**
  - the `internet-of-dogs` unit;
  - one commercial reference collar: Tractive GPS Dog 6 as the primary reference (global LTE-M, similar weight class), or PitPat GPS as the no-subscription reference;
  - a reference GNSS track logger logging at >= 1 Hz, whose own accuracy class is stated with the results.
- **Who wears it:**
  - **H1 (dev kit):** a person walks the routes with the collar rig. The dev kit is too heavy to put on an animal.
  - **H3 (rev 1):** pets wear it, under the trial protocol (number of pets, duration, owner consent), which is committed to the repository before the first run.
- **Mounting bias control:** device positions on the collar (left, right, top) rotate between runs, so body shadowing and antenna placement do not favor one device.
- **Matched budget and mode:**
  - Each device runs at the same reporting cadence where it is configurable. Otherwise it runs in the vendor default mode, and the effective cadence is recorded.
  - Normal and Live (or Lost) modes are tested separately.
  - The commercial reference is chosen from the same 3-year TCO band as the `internet-of-dogs` target (section 2), so neither device is compared against a more expensive class.
- **Environments:**
  - urban canyon (dense high-rise streets);
  - park or suburban (tree canopy, low-rise buildings);
  - open sky.

  Each environment gets at least 10 runs of at least 30 minutes per device configuration.
- **Recorded with every run:** `internet-of-dogs` firmware commit, commercial app and firmware version, SIM and operator, roaming partner, signal quality where available, location class, date, and route.

### 5.2 Metrics published in `docs/BENCHMARKS.md`

| Metric | Definition | Reported as |
| --- | --- | --- |
| Horizontal position error | Distance from each reported fix to the reference track, interpolated at the fix timestamp | Median and p95 per environment and device |
| Fix availability | Reported fixes divided by fixes expected at the effective cadence | Percentage per environment and device |
| End-to-end escape alert latency | Time from the safe-zone exit in the reference track to the alert on the owner's phone or client, using the same zone geometry on both systems | Median, p95, and missed alerts |
| Battery life, normalized | Average consumption (`mAh/day` = battery capacity / days to cutoff) and days to cutoff, measured separately for an at-home day profile (inside the home Wi-Fi zone) and an away day profile, in Normal and Live modes | `mAh/day` and `days`; `mAh/day` only where capacity is published or measured, otherwise days only, stated as such |
| 3-year TCO | Section 2, recomputed with measured MB/month, quoted BOM, and actual SIM pricing | USD per collar |

Commercial apps may not export raw fixes. Where a device offers no export, the extraction method (app history export, screenshots, or API) is stated, and so are its limits.

### 5.3 Publication commitments

- **Protocol before data:** this protocol, refined into a concrete trial plan, is committed before the first run. Later changes are versioned and explained.
- **Every run is published,** including failed runs, regressions, and every metric where a commercial device wins. A run is excluded only with a stated reason recorded before its results are examined.
- **Raw data ships with the results:** reference tracks, device fixes, and alert timestamps, with the first and last segments near private homes cropped to protect owner privacy.
- **Measurements win over targets.** When a measurement misses a target, the target in [hardware-research.md](hardware-research.md) and the figures in this document are revised. The measurement is not tuned away.

## Sources

Commercial figures were checked in December 2026 against vendor listings and support documents, including:

- Tractive US plans: <https://tractive.com/en-us/plans>
- Tractive Whistle FAQ (shutdown and migration offer): <https://tractive.com/en/fp/whistle>
- Whistle shutdown coverage: <https://www.engadget.com/wearables/whistle-pet-trackers-are-shutting-down-next-month-212828325.html>
- PitPat GPS: <https://www.pitpat.com/gps-tracker/>
- Fi battery life: <https://support.tryfi.com/hc/en-us/articles/9007912360723-Fi-Collar-Battery-Life>
- Fi Series 3+ launch: <https://9to5google.com/2025/06/02/fi-launches-series-3-plus-collar/>
- Apple AirTag: <https://www.apple.com/airtag/>
- Garmin Alpha T 20: Garmin product page and owner documentation (garmin.com)
