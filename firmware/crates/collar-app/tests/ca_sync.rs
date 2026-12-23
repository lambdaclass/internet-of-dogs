//! The CA sync outcomes that need a fault: an upload the modem refuses, a
//! record that cannot be saved, a certificate damaged in flash. The healthy
//! flow is the `ca_sync` self-test and `host-sim`'s `tests/provisioning.rs`.

#![allow(
    clippy::unwrap_used,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::cell::RefCell;

use collar_app::ca_sync::{CaSync, sync_ca_cert_to_modem};
use embassy_futures::block_on;
use sim7080g::sim::{SimConfig, SimModem, SimReply};
use sim7080g::{
    CellularConfig, HttpEndpoint, Modem, ModemSession, ModemSlot, SessionSettings, TlsConfig,
};
use storage::ConfigStore;
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};

type Flash = SimNorFlash<{ 4 * SECTOR_SIZE }>;
const REGION: std::ops::Range<u32> = 0..(4 * SECTOR_SIZE) as u32;
const PEM: &[u8] =
    b"-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUQ2E=\n-----END CERTIFICATE-----\n";
const SETTINGS: SessionSettings<'static> = SessionSettings::new(
    [7; 16],
    HttpEndpoint {
        base_url: "https://api.internet-of-dogs.test",
        tls: TlsConfig::Tls12 {
            ca_cert_name: "ca.pem",
        },
        bearer_token: Some("ptk_ca_sync_test"),
    },
    CellularConfig::new("iot.test"),
);

fn flash_with_certificate() -> Flash {
    let mut store = ConfigStore::new(Flash::new(), REGION).unwrap();
    block_on(store.save_ca_cert("ca.pem", PEM)).unwrap();
    store.into_flash()
}

fn sync<'s>(sim: &'s SimModem<'s>, flash: &mut Flash) -> CaSync {
    let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
    let session = ModemSession::new(&slot, SETTINGS);
    let mut store = ConfigStore::new(flash, REGION).unwrap();
    block_on(sync_ca_cert_to_modem(&session, &mut store, "ca.pem"))
}

#[test]
fn a_record_that_cannot_be_saved_is_reported_and_the_upload_repeated() {
    let mut flash = flash_with_certificate();
    let sim = SimModem::new(SimConfig::DEFAULT);
    // The only flash write of a sync is its record.
    flash.fail_after_ops(0, Tear::ALL[0]);
    let outcome = sync(&sim, &mut flash);
    assert!(
        matches!(outcome, CaSync::SyncedNotRecorded(meta, _) if meta.name() == "ca.pem"),
        "{outcome:?}"
    );
    assert!(outcome.to_string().contains("not recorded"), "{outcome}");
    assert_eq!(sim.stats().cert_bytes, PEM.len(), "the modem has it");

    // The next wake uploads it again, and records it this time.
    flash.restore_power();
    assert!(matches!(sync(&sim, &mut flash), CaSync::Synced(_)));
    let commands = sim.stats().commands;
    assert!(matches!(sync(&sim, &mut flash), CaSync::AlreadySynced(_)));
    assert_eq!(sim.stats().commands, commands);
}

#[test]
fn a_refused_upload_records_nothing() {
    let mut flash = flash_with_certificate();
    let sim = SimModem::new(SimConfig {
        faults: &[("AT+CFSWFILE", SimReply::Error)],
        ..SimConfig::DEFAULT
    });
    assert!(matches!(sync(&sim, &mut flash), CaSync::Modem(_, _)));
    sim.configure(|config| config.faults = &[]);
    assert!(matches!(sync(&sim, &mut flash), CaSync::Synced(_)));
}

#[test]
fn a_certificate_damaged_in_flash_is_never_sent() {
    let mut flash = flash_with_certificate();
    let at = flash
        .image()
        .windows(16)
        .position(|window| window == &PEM[32..48])
        .unwrap();
    flash.image_mut()[at] ^= 0x04;
    let sim = SimModem::new(SimConfig::DEFAULT);
    let outcome = sync(&sim, &mut flash);
    assert!(
        matches!(outcome, CaSync::Storage(_) | CaSync::MissingInFlash),
        "{outcome:?}"
    );
    assert_eq!(sim.stats().commands, 0);
}

#[test]
fn nothing_stored_leaves_the_modem_off() {
    let sim = SimModem::new(SimConfig::DEFAULT);
    assert_eq!(sync(&sim, &mut Flash::new()), CaSync::MissingInFlash);
    assert_eq!(sim.stats().boots, 0);
}
