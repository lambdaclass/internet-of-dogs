//! Host-side harness for the portable pet-tracker firmware crates.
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
//!
//! Later milestones point the scenario's uplink at the real backend.

pub mod drivers;
pub mod partitions;
pub mod report;
pub mod scenario;
