//! Host-side harness for the portable internet-of-dogs firmware crates.
//!
//! - [`report`]: a summary that links and exercises `tracker-core`,
//!   `sim7080g`, `axp2101` and `storage` on the host.
//! - [`drivers`]: the milestone 2 drivers run end to end against the
//!   `sim7080g` and `axp2101` simulators (`+CGNSINF` -> fix -> JSON, a full
//!   simulated wake with HTTPS upload, and the PMU bring-up).
//! - [`scenario`]: the milestone 1 multi-wake fault scenario, which runs the
//!   real wake-cycle controller and flash queue through backend outages, a
//!   lost acknowledgement, a power cut mid-write, a rejected fix, a critical
//!   battery and a boot loop.
//! - [`partitions`]: a validator for the board partition table.
//! - [`collar`]: the simulated collar of [`e2e`] and [`vopr`]. The real wake
//!   cycle, flash storage and `sim7080g::ModemSession` over the simulated
//!   modem, every upload handed to a [`collar::Carrier`].
//! - [`e2e`]: the milestone 3 end-to-end flow. The simulated collar with
//!   every upload bridged to a real HTTP backend (`host-sim e2e
//!   --backend-url http://localhost:8080` against `backend/docker-compose.yml`).
//! - [`backend_api`]: the typed backend calls, over a plain-HTTP `ureq`
//!   agent.
//! - [`mock_backend`]: an in-process model of the backend on
//!   `127.0.0.1:0`, so `cargo test` and `check-host.sh` run the same
//!   end-to-end flow without Docker (`host-sim e2e --mock`).
//! - [`deep_sleep`]: the milestone 4 boot path over simulated RTC memory.
//!   The board's own boot, panic and sleep bookkeeping
//!   (`collar_app::rtc_image`) on byte images, around the real wake cycle: an
//!   early wake inside an upload backoff, a crash loop that trips the
//!   breaker and recovers after the cooldown, an unannounced watchdog reset
//!   and a power loss.
//! - [`provision`]: milestone 5 runtime provisioning. `host-sim provision`
//!   builds a verified image of the board's `config` partition (identity,
//!   backend, APN, CA certificate, initial mode) through the real
//!   `ConfigStore`; `host-sim inspect-config` reads one back (token always
//!   redacted).
//! - [`vopr`]: milestone V4, the deterministic end-to-end fault simulation.
//!   A seed drives the simulated collar through an in-process fault proxy
//!   that forwards over HTTP to the real backend, an independent oracle
//!   checks every invariant, and the logical trace hashes identically on
//!   every replay (`host-sim vopr --backend-url http://localhost:8080
//!   --seed 0x5eed0000`).

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "a verifier must stop at a harness bug, not hide it behind a default"
)]

pub mod backend_api;
pub mod collar;
pub mod deep_sleep;
pub mod drivers;
pub mod e2e;
pub mod mock_backend;
pub mod partitions;
pub mod provision;
pub mod report;
pub mod scenario;
pub mod vopr;
