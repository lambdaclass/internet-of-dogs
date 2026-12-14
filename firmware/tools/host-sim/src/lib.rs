//! Host-side harness for the portable pet-tracker firmware crates.
//!
//! Milestone 0 provides a summary report that links and exercises
//! `tracker-core`, `sim7080g`, `axp2101` and `storage` on the host, and a
//! validator for the board partition table. Later milestones grow this crate
//! into an end-to-end simulator (fake GNSS and uplink behind the
//! `tracker_core::ports` traits) that talks to the real backend.

pub mod partitions;
pub mod report;
